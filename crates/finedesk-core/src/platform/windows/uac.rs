use std::fs;
use std::io::Read;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE,
    REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    STARTF_USESHOWWINDOW, STARTUPINFOW, WaitForSingleObject,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetShellWindow, GetWindowThreadProcessId, SW_HIDE, SW_SHOWNORMAL,
};
use windows::core::{PCWSTR, w};

use super::service_manager::{
    ServiceInstallAction, apply_service_action, start_finedesk_service, stop_finedesk_service,
};

use crate::engines::sunshine::{
    SunshineConfigOptions, merge_optimal_sunshine_conf, resolve_real_config_path,
    set_sunshine_conf_key_only,
};
use crate::platform::windows::firewall::{
    FINEDESK_MOONLIGHT_RULE_NAME, FINEDESK_PAIRING_BRIDGE_RULE_NAME, FINEDESK_RDP_RULE_NAME,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ElevatedUpdateInstall {
    pub installer_path: String,
    pub expected_sha256: String,
    #[serde(default)]
    pub silent_args: Vec<String>,
    #[serde(default)]
    pub wait_for_pid: Option<u32>,
    #[serde(default)]
    pub stop_service_before_install: bool,
    #[serde(default)]
    pub start_service_after_install: bool,
    #[serde(default)]
    pub relaunch_exe_path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ElevatedApplyPlan {
    #[serde(default)]
    pub install_sunshine_msi_path: Option<String>,
    #[serde(default)]
    pub install_tailscale_msi_path: Option<String>,
    #[serde(default)]
    pub tailscale_auth_key: Option<String>,
    /// Start `Tailscale` Windows service (`start= auto` + `net start`), enable `--unattended`,
    /// and wake an already-authenticated node without spawning `tailscale-ipn.exe` or browser.
    #[serde(default)]
    pub repair_tailscale_service: bool,
    #[serde(default)]
    pub sunshine_config_path: Option<String>,
    #[serde(default)]
    pub apply_optimal_sunshine_config: bool,
    pub sync_refresh_rate: bool,
    pub use_nvenc: bool,
    #[serde(default)]
    pub reset_sunshine_creds: Option<(String, String)>,
    pub restart_sunshine_service: bool,
    pub enable_scoped_rdp_100_64: bool,
    #[serde(default)]
    pub enable_pairing_bridge_fw_100_64: bool,
    #[serde(default)]
    pub allow_lan_in_pairing_bridge_fw: bool,
    /// Optional path to `Moonlight.exe` to pre-authorize in Windows Firewall (zero extra UAC).
    #[serde(default)]
    pub allow_moonlight_firewall_exe_path: Option<String>,
    #[serde(default)]
    pub restore_sunshine_conf_from_latest_bak: bool,
    #[serde(default)]
    pub remove_finedesk_firewall_rules: bool,
    #[serde(default)]
    pub stop_sunshine_service: bool,
    #[serde(default)]
    pub hide_engine_trays: bool,
    /// Optional surgical update to `virtual_sink` in `sunshine.conf` (`Some("")` clears it).
    #[serde(default)]
    pub set_virtual_sink: Option<String>,
    #[serde(default)]
    pub finedesk_service_action: Option<ServiceInstallAction>,
    #[serde(default)]
    pub disable_fast_startup_hiberboot: bool,
    #[serde(default)]
    pub elevated_update_install: Option<ElevatedUpdateInstall>,
    pub status_output_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineTrayStatus {
    pub sunshine_installed: bool,
    pub sunshine_tray_hidden: bool,
    pub tailscale_installed: bool,
    pub tailscale_tray_hidden: bool,
    pub all_hidden: bool,
}

/// Returns `true` strictly when the real Windows SCM `SunshineService` is registered.
pub fn is_sunshine_service_registered() -> bool {
    read_sunshine_image_path_from_registry().is_some()
}

/// Inspect whether Sunshine and Tailscale tray icons are already silenced on this machine.
pub fn probe_engine_tray_status() -> EngineTrayStatus {
    let conf_path = resolve_sunshine_conf_after_install(None);
    let sunshine_installed = read_sunshine_image_path_from_registry().is_some()
        || conf_path.exists()
        || Path::new(r"C:\Program Files\Sunshine\sunshine.exe").is_file();
    let sunshine_tray_hidden = if !sunshine_installed {
        true
    } else {
        fs::read_to_string(&conf_path)
            .ok()
            .is_some_and(|txt| {
                txt.lines().any(|line| {
                    let t = line.trim();
                    if let Some((k, v)) = t.split_once('=') {
                        k.trim().eq_ignore_ascii_case("system_tray")
                            && matches!(
                                v.trim().to_ascii_lowercase().as_str(),
                                "disabled" | "false" | "0" | "no" | "off"
                            )
                    } else {
                        false
                    }
                })
            })
    };

    let tailscale_installed = find_tailscale_cli_exe().is_some();
    let tailscale_tray_hidden = if !tailscale_installed {
        true
    } else {
        let common_lnk = Path::new(
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Startup\Tailscale.lnk",
        );
        let user_lnk = std::env::var("APPDATA")
            .ok()
            .map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs\Startup\Tailscale.lnk"));
        let has_startup_lnk =
            common_lnk.exists() || user_lnk.as_ref().is_some_and(|p| p.exists());
        let ipn_running = Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq tailscale-ipn.exe", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()
            .is_some_and(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .to_ascii_lowercase()
                    .contains("tailscale-ipn.exe")
            });
        !has_startup_lnk && !ipn_running
    };

    EngineTrayStatus {
        sunshine_installed,
        sunshine_tray_hidden,
        tailscale_installed,
        tailscale_tray_hidden,
        all_hidden: sunshine_tray_hidden && tailscale_tray_hidden,
    }
}

fn configure_service_autostart_and_recovery(service_name: &str) {
    let _ = Command::new("sc.exe")
        .args(["config", service_name, "start=", "auto"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = Command::new("sc.exe")
        .args([
            "failure",
            service_name,
            "reset=",
            "86400",
            "actions=",
            "restart/5000/restart/10000/restart/30000",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

/// Remove Tailscale's Startup tray shortcut and close `tailscale-ipn.exe` while ensuring
/// Windows Tailscale `Unattended Mode` (`ForceDaemon = true`) is enabled so the background
/// Windows Service (`Tailscale` / `tailscaled.exe`) ALWAYS reconnects automatically after reboot.
fn silence_tailscale_tray_gui() -> Vec<String> {
    let mut logs = Vec::new();
    if let Some(ts_exe) = find_tailscale_cli_exe() {
        configure_service_autostart_and_recovery("Tailscale");
        let _ = Command::new("net")
            .args(["start", "Tailscale"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        let set_ok = Command::new(&ts_exe)
            .args(["set", "--unattended"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .is_ok_and(|s| s.success());
        if set_ok {
            logs.push("已开启 Tailscale 无人值守模式（--unattended），重启电脑后自动重连跨网私网".into());
        }
    }

    let mut candidates = vec![PathBuf::from(
        r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Startup\Tailscale.lnk",
    )];
    if let Ok(appdata) = std::env::var("APPDATA") {
        candidates.push(
            PathBuf::from(appdata)
                .join(r"Microsoft\Windows\Start Menu\Programs\Startup\Tailscale.lnk"),
        );
    }
    for lnk in candidates {
        if lnk.exists() {
            if fs::remove_file(&lnk).is_ok() {
                logs.push(format!("已移除后台私网托盘开机自启项: {}", lnk.display()));
            }
        }
    }

    let _ = Command::new("taskkill")
        .args(["/IM", "tailscale-ipn.exe", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();

    if let Some(ts_exe) = find_tailscale_cli_exe() {
        let _ = Command::new("net")
            .args(["start", "Tailscale"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        let _ = Command::new(&ts_exe)
            .args(["set", "--unattended"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        logs.push("已隐藏跨网私网托盘图标，后台服务继续无人值守运行".into());
    }
    logs
}

/// Ensure `system_tray = disabled` is set in `sunshine.conf` without altering unrelated settings.
fn ensure_sunshine_tray_disabled_only(existing: &str) -> (String, bool) {
    let mut found = false;
    let mut changed = false;
    let mut out = Vec::new();
    for raw in existing.lines() {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim().eq_ignore_ascii_case("system_tray") {
                    found = true;
                    if !matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "disabled" | "false" | "0"
                    ) {
                        changed = true;
                    }
                    out.push("system_tray = disabled".to_string());
                    continue;
                }
            }
        }
        out.push(raw.to_string());
    }
    if !found {
        changed = true;
        if !out.is_empty() && !out.last().unwrap().is_empty() {
            out.push(String::new());
        }
        out.push("system_tray = disabled".to_string());
    }
    let mut joined = out.join("\n");
    if !joined.ends_with('\n') {
        joined.push('\n');
    }
    (joined, changed)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElevatedApplyResult {
    pub success: bool,
    pub logs: Vec<String>,
    pub backup_path: Option<String>,
}

fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn read_sunshine_image_path_from_registry() -> Option<String> {
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Services\SunshineService"),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if status.is_err() {
        return None;
    }

    let mut data_type = REG_VALUE_TYPE::default();
    let mut byte_len = 0u32;
    let q1 = unsafe {
        RegQueryValueExW(
            hkey,
            w!("ImagePath"),
            None,
            Some(&mut data_type),
            None,
            Some(&mut byte_len),
        )
    };
    if q1.is_err() || byte_len == 0 {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        return None;
    }

    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let q2 = unsafe {
        RegQueryValueExW(
            hkey,
            w!("ImagePath"),
            None,
            Some(&mut data_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut byte_len),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if q2.is_err() {
        return None;
    }

    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(
        std::ffi::OsString::from_wide(&buf[..len])
            .to_string_lossy()
            .trim()
            .to_string(),
    )
}

fn resolve_sunshine_conf_after_install(explicit: Option<&str>) -> PathBuf {
    if let Some(p) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(p);
    }
    if let Some(img) = read_sunshine_image_path_from_registry() {
        return resolve_real_config_path(&img);
    }
    PathBuf::from(r"C:\Program Files\Sunshine\config\sunshine.conf")
}

fn resolve_sunshine_exe_from_conf(conf_path: &Path) -> PathBuf {
    // conf_path = C:\Program Files\Sunshine\config\sunshine.conf -> parent -> parent -> sunshine.exe
    if let Some(root) = conf_path.parent().and_then(Path::parent) {
        let candidate = root.join("sunshine.exe");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(r"C:\Program Files\Sunshine\sunshine.exe")
}

fn find_latest_sunshine_conf_backup(conf_path: &Path) -> Option<PathBuf> {
    let dir = conf_path.parent()?;
    let mut backups: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("sunshine.conf.bak."))
        })
        .collect();
    // Timestamp suffix `%Y%m%d_%H%M%S` sorts chronologically by filename
    backups.sort();
    backups.pop()
}

fn secure_delete_temp_plan(plan_path: &Path) {
    if let Ok(meta) = fs::metadata(plan_path) {
        let zeros = vec![0u8; (meta.len() as usize).min(65536)];
        let _ = fs::write(plan_path, zeros);
    }
    let _ = fs::remove_file(plan_path);
}

fn find_tailscale_cli_exe() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Tailscale\tailscale.exe"),
    ];
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    None
}

/// Elevated repair for a stopped or non-unattended Tailscale Windows service:
/// 1) Forces `Tailscale` Windows Service startup type to `auto` (`sc.exe config Tailscale start= auto`)
/// 2) Starts `Tailscale` Windows Service (`net start Tailscale`) and waits for LocalAPI readiness
/// 3) Permanently enables `--unattended` (`ForceDaemon = true`) and resumes if already logged in.
fn repair_tailscale_service_elevated() -> (bool, Vec<String>) {
    let mut logs = Vec::new();
    let Some(ts_exe) = find_tailscale_cli_exe() else {
        logs.push("未找到 Tailscale CLI（C:\\Program Files\\Tailscale\\tailscale.exe）".into());
        return (false, logs);
    };

    configure_service_autostart_and_recovery("Tailscale");
    let sc_out = Command::new("sc.exe")
        .args(["config", "Tailscale", "start=", "auto"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    if sc_out.as_ref().is_ok_and(|o| o.status.success()) {
        logs.push("已将 Tailscale 系统服务设为开机自动启动并启用崩溃自动拉起".into());
    }

    let start_out = Command::new("net")
        .args(["start", "Tailscale"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match start_out {
        Ok(o) if o.status.success() => logs.push("已拉起 Tailscale Windows 后台服务".into()),
        Ok(o) => {
            let combined = format!(
                "{} {}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            // Exit code 2 with "already been started" / "已经启动" is healthy
            if o.status.code() == Some(2)
                || combined.contains("2182")
                || combined.to_ascii_lowercase().contains("already")
                || combined.contains("已经启动")
            {
                logs.push("Tailscale Windows 后台服务已在运行".into());
            } else {
                logs.push(format!("启动 Tailscale 服务返回: {}", combined.trim()));
            }
        }
        Err(e) => logs.push(format!("调用 net start Tailscale 失败: {e}")),
    }

    // Wait up to 8s for tailscaled LocalAPI to answer valid JSON
    let mut state_str = String::from("StoppedOrNeedsLogin");
    for _ in 0..16 {
        let st = crate::engines::tailscale::query_local_tailscale();
        state_str = st.backend_state.clone();
        if st.installed && state_str != "StoppedOrNeedsLogin" && state_str != "ParseError" {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }

    let set_out = Command::new(&ts_exe)
        .args(["set", "--unattended"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match set_out {
        Ok(o) if o.status.success() => {
            logs.push("已管理员写入 Tailscale 无人值守模式（--unattended）".into());
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if !err.is_empty() {
                logs.push(format!("tailscale set --unattended 提示: {err}"));
            }
        }
        Err(e) => logs.push(format!("执行 tailscale set --unattended 失败: {e}")),
    }

    if !matches!(state_str.as_str(), "Running" | "NeedsLogin" | "NeedsMachineAuth") {
        let up_out = Command::new(&ts_exe)
            .args(["up", "--unattended", "--timeout=15s"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        match up_out {
            Ok(o) if o.status.success() => {
                logs.push("已成功唤醒跨外网私网并切入无人值守模式".into());
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
                let msg = if !err.is_empty() { err } else { out };
                if !msg.is_empty() {
                    logs.push(format!("tailscale up 提示: {msg}"));
                }
            }
            Err(e) => logs.push(format!("执行 tailscale up 失败: {e}")),
        }
    }

    // Re-check final live status
    let final_st = crate::engines::tailscale::query_local_tailscale();
    let ok = final_st.installed && final_st.backend_state == "Running";
    logs.push(format!("修复后跨网最终状态: {}", final_st.backend_state));
    (ok, logs)
}

/// Join Tailscale unattended using an AuthKey passed via `file:<ephemeral_path>` so the key never
/// appears in Windows process command-line auditing logs, and securely wipe the temp file immediately.
fn run_tailscale_authkey_join(auth_key: &str) -> Result<String, String> {
    let clean = auth_key.trim();
    if !clean.starts_with("tskey-") {
        return Err("组网密钥格式无效（应以 tskey-auth- 开头）".to_string());
    }

    // Wait up to 15 seconds for freshly installed Tailscale CLI & service to initialize
    let mut cli_exe = None;
    for _ in 0..30 {
        if let Some(p) = find_tailscale_cli_exe() {
            cli_exe = Some(p);
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let exe = cli_exe
        .ok_or_else(|| "未找到 Tailscale CLI（C:\\Program Files\\Tailscale\\tailscale.exe）".to_string())?;

    // Ensure Tailscale Windows service is configured auto-start & running before invoking `tailscale up`
    configure_service_autostart_and_recovery("Tailscale");
    let _ = Command::new("net")
        .args(["start", "Tailscale"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let key_file = std::env::temp_dir().join(format!(
        "finedesk_tskey_{}_{}.tmp",
        std::process::id(),
        stamp
    ));
    fs::write(&key_file, clean.as_bytes()).map_err(|e| format!("写入临时组网密钥失败: {e}"))?;

    let arg_auth = format!("--auth-key=file:{}", key_file.to_string_lossy());
    let mut last_err = String::new();
    let mut succeeded = false;

    // Retry briefly if tailscaled daemon is still booting right after MSI installation
    for attempt in 0..3 {
        let out = Command::new(&exe)
            .args(["up", &arg_auth, "--unattended", "--timeout=25s"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        match out {
            Ok(o) if o.status.success() => {
                succeeded = true;
                break;
            }
            Ok(o) => {
                let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&o.stdout).trim().to_string();
                last_err = if !stderr.is_empty() { stderr } else { stdout };
                if attempt < 2 {
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
            Err(e) => {
                last_err = format!("调用 tailscale.exe 失败: {e}");
                break;
            }
        }
    }

    // Zero-overwrite & delete ephemeral key file immediately regardless of outcome
    secure_delete_temp_plan(&key_file);

    if succeeded {
        Ok("已通过组网密钥静默加入安全跨网私网（免浏览器登录，已启用无人值守模式）".into())
    } else {
        Err(if last_err.is_empty() {
            "tailscale up 返回失败，请检查网络连接或密钥是否已过期/已使用".into()
        } else {
            last_err
        })
    }
}

fn run_msi_silent_install(msi_path: &str, extra_props: &[&str]) -> Result<i32, String> {
    if !Path::new(msi_path).is_file() {
        return Err(format!("安装包不存在: {msi_path}"));
    }
    // Retry briefly on 1618 (ERROR_INSTALL_ALREADY_RUNNING) when Windows Update or another
    // MSI holds the Windows Installer mutex during NSIS POSTINSTALL.
    for attempt in 0..4u32 {
        let mut cmd = Command::new("msiexec.exe");
        cmd.arg("/i")
            .arg(msi_path)
            .arg("/qn")
            .arg("/norestart");
        for prop in extra_props {
            cmd.arg(prop);
        }
        let status = cmd
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| format!("启动 msiexec 静默安装失败: {e}"))?;
        let code = status.code().unwrap_or(-1);
        // 0 = success, 3010 = success (reboot recommended)
        if code == 0 || code == 3010 {
            return Ok(code);
        }
        if code == 1618 && attempt < 3 {
            std::thread::sleep(Duration::from_secs(3));
            continue;
        }
        return Err(format!("msiexec 静默安装返回错误码 {code}"));
    }
    Err("msiexec 静默安装重试超时（错误码 1618）".to_string())
}

/// If Sunshine binaries exist after MSI install (or from a prior partial install where MSI
/// skipped `CA_SunshineInstallSilent` because `NOT Installed` was false), ensure `SunshineService`
/// and its firewall rules are explicitly registered via Sunshine's official scripts.
fn ensure_sunshine_service_registered_fallback() -> Vec<String> {
    let mut logs = Vec::new();
    if is_sunshine_service_registered() {
        return logs;
    }
    let install_bat = Path::new(r"C:\Program Files\Sunshine\scripts\install-service.bat");
    if install_bat.is_file() {
        let _ = Command::new("cmd.exe")
            .args(["/C", &install_bat.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        let fw_bat = Path::new(r"C:\Program Files\Sunshine\scripts\add-firewall-rule.bat");
        if fw_bat.is_file() {
            let _ = Command::new("cmd.exe")
                .args(["/C", &fw_bat.to_string_lossy()])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
        if is_sunshine_service_registered() {
            logs.push("已通过官方脚本兜底注册 SunshineService 系统服务与防火墙规则".into());
        } else {
            logs.push("警告：执行 Sunshine 服务注册脚本后仍未检测到 SunshineService".into());
        }
    }
    logs
}

pub const DETACHED_UPDATER_HELPER_PREFIX: &str = "finedesk_updater_helper_";

/// Format command-line arguments safely for Win32 `ShellExecuteW` `lpParameters`.
pub fn format_shell_execute_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| {
            if arg.is_empty()
                || arg
                    .chars()
                    .any(|c| c.is_whitespace() || c == '"')
            {
                format!("\"{}\"", arg.replace('"', "\\\""))
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Copy the current FineDesk executable to a detached temporary path outside `$INSTDIR`
/// before launching an elevated self-update, so Windows Restart Manager / NSIS silent
/// overwrite never encounters a file lock or kills the active updater helper process.
pub fn stage_detached_elevated_helper(
    source_exe: &Path,
    temp_dir: &Path,
    pid: u32,
    stamp: u64,
) -> Result<PathBuf, String> {
    if !source_exe.is_file() {
        return Err(format!(
            "待复制的提权更新助手源文件不存在: {}",
            source_exe.display()
        ));
    }
    fs::create_dir_all(temp_dir)
        .map_err(|e| format!("创建临时提权更新助手目录失败: {e}"))?;

    // Best-effort cleanup of stale detached helpers from prior updates.
    if let Ok(entries) = fs::read_dir(temp_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                    if name.starts_with(DETACHED_UPDATER_HELPER_PREFIX)
                        && name.ends_with(".exe")
                    {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
        }
    }

    let helper_path =
        temp_dir.join(format!("{DETACHED_UPDATER_HELPER_PREFIX}{pid}_{stamp}.exe"));
    fs::copy(source_exe, &helper_path)
        .map_err(|e| format!("复制独立提权更新助手到临时目录失败: {e}"))?;
    Ok(helper_path)
}

/// Launch an installer or system binary elevated (`runas`) via Win32 `ShellExecuteW`.
/// Required for `perMachine` NSIS installers (`RequestExecutionLevel admin`), where
/// direct `CreateProcessW` / `Command::spawn` from a standard user fails with OS Error 740.
pub fn launch_program_elevated(program: &str, args: &[String]) -> Result<(), String> {
    let prog_wide = to_wide_null(program);
    let params = format_shell_execute_args(args);
    let params_wide = to_wide_null(&params);
    let params_ptr = if params.is_empty() {
        PCWSTR::null()
    } else {
        PCWSTR(params_wide.as_ptr())
    };

    let result = unsafe {
        ShellExecuteW(
            Some(HWND::default()),
            w!("runas"),
            PCWSTR(prog_wide.as_ptr()),
            params_ptr,
            PCWSTR::null(),
            SW_HIDE,
        )
    };

    if (result.0 as isize) <= 32 {
        return Err(format!(
            "管理员授权被取消或启动安装程序失败（ShellExecuteW 返回码: {}）",
            result.0 as isize
        ));
    }
    Ok(())
}

/// Launch a detached temp copy of the current FineDesk executable elevated (`runas`)
/// with `--elevated-apply <plan_path>` so `$INSTDIR\finedesk-app.exe` remains completely
/// unlocked during silent NSIS upgrade.
pub fn launch_detached_self_elevated(plan_path: &Path) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取自身可执行路径: {e}"))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let helper_exe =
        stage_detached_elevated_helper(&exe, &std::env::temp_dir(), std::process::id(), stamp)?;
    let args = vec![
        "--elevated-apply".to_string(),
        plan_path.to_string_lossy().into_owned(),
    ];
    if let Err(err) = launch_program_elevated(&helper_exe.to_string_lossy(), &args) {
        let _ = fs::remove_file(&helper_exe);
        return Err(err);
    }
    Ok(helper_exe)
}

fn schedule_self_delete_on_reboot_if_detached_helper() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(
            existing_file_name: *const u16,
            new_file_name: *const u16,
            flags: u32,
        ) -> i32;
    }
    const MOVEFILE_DELAY_UNTIL_REBOOT: u32 = 0x0000_0004;

    if let Ok(exe) = std::env::current_exe() {
        let is_detached = exe
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.starts_with(DETACHED_UPDATER_HELPER_PREFIX));
        if is_detached {
            let exe_wide = to_wide_null(&exe.to_string_lossy());
            unsafe {
                let _ = MoveFileExW(exe_wide.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
            }
        }
    }
}

/// Launch current FineDesk executable elevated (`runas`) with `--elevated-apply <plan_path>`.
pub fn launch_self_elevated(plan_path: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取自身可执行路径: {e}"))?;
    let exe_wide = to_wide_null(&exe.to_string_lossy());
    let params = format!("--elevated-apply \"{}\"", plan_path.to_string_lossy());
    let params_wide = to_wide_null(&params);

    let result = unsafe {
        ShellExecuteW(
            Some(HWND::default()),
            w!("runas"),
            PCWSTR(exe_wide.as_ptr()),
            PCWSTR(params_wide.as_ptr()),
            PCWSTR::null(),
            SW_HIDE,
        )
    };

    if (result.0 as isize) <= 32 {
        return Err(format!(
            "管理员授权被取消或启动失败（ShellExecuteW 返回码: {}）",
            result.0 as isize
        ));
    }
    Ok(())
}

/// Executed inside the elevated `--elevated-apply` child process.
pub fn execute_elevated_plan(plan_path: &Path) -> ElevatedApplyResult {
    let mut logs = Vec::new();
    let mut backup_path = None;

    let raw = match fs::read_to_string(plan_path) {
        Ok(s) => s,
        Err(e) => {
            return ElevatedApplyResult {
                success: false,
                logs: vec![format!("读取部署计划失败: {e}")],
                backup_path: None,
            };
        }
    };

    let plan: ElevatedApplyPlan = match serde_json::from_str(&raw) {
        Ok(p) => p,
        Err(e) => {
            secure_delete_temp_plan(plan_path);
            return ElevatedApplyResult {
                success: false,
                logs: vec![format!("解析部署计划 JSON 失败: {e}")],
                backup_path: None,
            };
        }
    };

    // Immediately wipe temporary plan file so any ephemeral takeover secret never lingers on disk.
    secure_delete_temp_plan(plan_path);

    let mut all_ok = true;
    let mut sunshine_touched = false;

    // 1. Silent install Sunshine MSI (if missing)
    if let Some(msi_path) = plan
        .install_sunshine_msi_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match run_msi_silent_install(msi_path, &[]) {
            Ok(code) => {
                sunshine_touched = true;
                logs.extend(ensure_sunshine_service_registered_fallback());
                configure_service_autostart_and_recovery("SunshineService");
                logs.push(format!("已静默安装超清被控引擎服务并启用开机自动启动（退出码 {code}）"));
            }
            Err(e) => {
                all_ok = false;
                logs.push(format!("静默安装被控引擎失败: {e}"));
            }
        }
    }

    // 2. Silent install Tailscale MSI (if missing & requested)
    if all_ok {
        if let Some(msi_path) = plan
            .install_tailscale_msi_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match run_msi_silent_install(msi_path, &["TS_UNATTENDEDMODE=always", "TS_NOLAUNCH=1"]) {
                Ok(code) => {
                    logs.push(format!("已静默安装跨网安全私网服务（退出码 {code}）"));
                    logs.extend(silence_tailscale_tray_gui());
                }
                Err(e) => {
                    all_ok = false;
                    logs.push(format!("静默安装跨网安全私网失败: {e}"));
                }
            }
        }
    }

    // 2b. Unattended cross-internet onboarding via official `tailscale up --auth-key=file:<tmp> --unattended`
    if all_ok {
        if let Some(auth_key) = plan
            .tailscale_auth_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match run_tailscale_authkey_join(auth_key) {
                Ok(msg) => logs.push(msg),
                Err(e) => {
                    all_ok = false;
                    logs.push(format!("自动加入跨网组网失败: {e}"));
                }
            }
        }
    }

    // 2c. Repair stopped/non-unattended Tailscale Windows service via elevated `sc config` + `net start` + `--unattended`
    if all_ok && plan.repair_tailscale_service {
        let (repaired_ok, repair_logs) = repair_tailscale_service_elevated();
        logs.extend(repair_logs);
        if !repaired_ok {
            all_ok = false;
        }
    }

    // 3. Backup and write optimal sunshine.conf
    let resolved_conf = resolve_sunshine_conf_after_install(plan.sunshine_config_path.as_deref());
    let should_apply_conf = plan.apply_optimal_sunshine_config || plan.sunshine_config_path.is_some();
    if all_ok && should_apply_conf {
        if let Some(parent) = resolved_conf.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let existing = fs::read_to_string(&resolved_conf).unwrap_or_default();
        if resolved_conf.exists() {
            let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
            let bak = resolved_conf.with_extension(format!("conf.bak.{stamp}"));
            match fs::copy(&resolved_conf, &bak) {
                Ok(_) => {
                    let bak_s = bak.to_string_lossy().into_owned();
                    logs.push(format!("已备份原配置至: {bak_s}"));
                    backup_path = Some(bak_s);
                }
                Err(e) => {
                    all_ok = false;
                    logs.push(format!("备份原配置失败（已中止覆写）: {e}"));
                }
            }
        }

        if all_ok {
            let opts = SunshineConfigOptions {
                sync_refresh_rate: plan.sync_refresh_rate,
                use_nvenc: plan.use_nvenc,
                revert_delay_ms: 1500,
            };
            let (merged, diffs) = merge_optimal_sunshine_conf(&existing, &opts);
            if diffs.is_empty() && resolved_conf.exists() {
                logs.push("底层画质配置文件已符合最佳基线，无需重复修改".into());
            } else {
                match fs::write(&resolved_conf, merged) {
                    Ok(_) => {
                        sunshine_touched = true;
                        logs.push(format!(
                            "已应用 1:1 像素对齐与 4:4:4 优化参数（变更 {} 项）",
                            diffs.len()
                        ));
                    }
                    Err(e) => {
                        all_ok = false;
                        logs.push(format!("写入底层配置文件失败: {e}"));
                    }
                }
            }
        }
    }

    // 3b. Silence engine tray icons when requested even without full config rewrite
    if all_ok && plan.hide_engine_trays {
        logs.extend(silence_tailscale_tray_gui());
        if !should_apply_conf && resolved_conf.exists() {
            let existing = fs::read_to_string(&resolved_conf).unwrap_or_default();
            let (updated, changed) = ensure_sunshine_tray_disabled_only(&existing);
            if changed {
                let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
                let bak = resolved_conf.with_extension(format!("conf.bak.{stamp}"));
                if fs::copy(&resolved_conf, &bak).is_ok() {
                    backup_path = Some(bak.to_string_lossy().into_owned());
                }
                match fs::write(&resolved_conf, updated) {
                    Ok(_) => {
                        sunshine_touched = true;
                        logs.push("已开启被控服务无托盘静默模式（system_tray = disabled）".into());
                    }
                    Err(e) => {
                        all_ok = false;
                        logs.push(format!("写入无托盘配置失败: {e}"));
                    }
                }
            } else {
                logs.push("被控服务已处于无托盘静默模式".into());
            }
        }
    }

    // 3c. Optional surgical `virtual_sink` update (host auto-mute during remote session)
    if all_ok {
        if let Some(ref sink_val) = plan.set_virtual_sink {
            if let Some(parent) = resolved_conf.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let existing = fs::read_to_string(&resolved_conf).unwrap_or_default();
            let target = {
                let t = sink_val.trim();
                if t.is_empty() { None } else { Some(t) }
            };
            let (updated, changed) = set_sunshine_conf_key_only(&existing, "virtual_sink", target);
            if changed {
                if resolved_conf.exists() {
                    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
                    let bak = resolved_conf.with_extension(format!("conf.bak.{stamp}"));
                    if fs::copy(&resolved_conf, &bak).is_ok() {
                        backup_path = Some(bak.to_string_lossy().into_owned());
                    }
                }
                match fs::write(&resolved_conf, updated) {
                    Ok(_) => {
                        sunshine_touched = true;
                        if target.is_some() {
                            logs.push("已写入宿主机远控自动静音通道（virtual_sink）".into());
                        } else {
                            logs.push("已关闭宿主机远控自动静音（移除 virtual_sink）".into());
                        }
                    }
                    Err(e) => {
                        all_ok = false;
                        logs.push(format!("写入宿主机静音配置失败: {e}"));
                    }
                }
            }
        }
    }

    // 4. Optional lossless credential takeover via official `sunshine.exe <conf> --creds <user> <pass>`
    if all_ok {
        if let Some((ref user, ref pass)) = plan.reset_sunshine_creds {
            let exe_path = resolve_sunshine_exe_from_conf(&resolved_conf);
            let work_dir = exe_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\Sunshine"));
            let mut cmd = Command::new(&exe_path);
            cmd.current_dir(&work_dir);
            if resolved_conf.exists() {
                cmd.arg(&resolved_conf);
            }
            cmd.args(["--creds", user.as_str(), pass.as_str()])
                .creation_flags(CREATE_NO_WINDOW);

            match cmd.status() {
                Ok(s) if s.success() => {
                    sunshine_touched = true;
                    logs.push("已由 FineDesk 无损接管本机被控服务内部凭据（保留原有已配对设备）".into());
                }
                Ok(s) => {
                    all_ok = false;
                    logs.push(format!("托管重置底层服务凭据返回非零退出码: {s}"));
                }
                Err(e) => {
                    all_ok = false;
                    logs.push(format!("调用底层服务凭据接口失败: {e}"));
                }
            }
        }
    }

    // 5. Start or restart SunshineService cleanly when required
    if all_ok && (plan.restart_sunshine_service || sunshine_touched) {
        let _ = Command::new("net")
            .args(["stop", "SunshineService"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        std::thread::sleep(Duration::from_millis(1200));

        let start_out = Command::new("net")
            .args(["start", "SunshineService"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        match start_out {
            Ok(o) if o.status.success() => {
                logs.push("已启动被控引擎服务（硬件编码器初始化约需 15-25 秒）".into());
            }
            Ok(o) => {
                // Exit code 2 often means service is already running; check with `sc query`
                let query_running = Command::new("sc")
                    .args(["query", "SunshineService"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
                    .ok()
                    .is_some_and(|q| String::from_utf8_lossy(&q.stdout).contains("RUNNING"));
                if query_running {
                    logs.push("被控引擎服务已在运行中".into());
                } else {
                    all_ok = false;
                    logs.push(format!(
                        "启动被控引擎服务返回非零状态: {:?} {}",
                        o.status.code(),
                        String::from_utf8_lossy(&o.stderr).trim()
                    ));
                }
            }
            Err(e) => {
                all_ok = false;
                logs.push(format!("启动被控引擎服务异常: {e}"));
            }
        }
    }

    // 6. Strictly scoped emergency RDP rule (ONLY 100.64.0.0/10)
    if all_ok && plan.enable_scoped_rdp_100_64 {
        let _ = Command::new("reg")
            .args([
                "add",
                r"HKLM\SYSTEM\CurrentControlSet\Control\Terminal Server",
                "/v",
                "fDenyTSConnections",
                "/t",
                "REG_DWORD",
                "/d",
                "0",
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status();

        let _ = Command::new("netsh")
            .args([
                "advfirewall",
                "firewall",
                "delete",
                "rule",
                &format!("name={FINEDESK_RDP_RULE_NAME}"),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status();

        let fw = Command::new("netsh")
            .args([
                "advfirewall",
                "firewall",
                "add",
                "rule",
                &format!("name={FINEDESK_RDP_RULE_NAME}"),
                "dir=in",
                "action=allow",
                "protocol=TCP",
                "localport=3389",
                "remoteip=100.64.0.0/10",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status();

        match fw {
            Ok(s) if s.success() => {
                logs.push(
                    "已启用仅限 Tailscale (100.64.0.0/10) 入站的应急 RDP 防火墙规则（未强杀 TermService）"
                        .into(),
                );
            }
            _ => {
                all_ok = false;
                logs.push("配置应急 RDP 防火墙规则失败".into());
            }
        }
    }

    // 7. Strictly scoped FineDesk pairing & P2P file-transfer bridge rule (TCP 47995)
    //    Allows Tailscale (100.64.0.0/10) and optionally RFC1918 private LAN ONLY — never public internet.
    //    Always run when requested (even if an optional MSI step warned) so LAN pairing is never left blocked.
    if plan.enable_pairing_bridge_fw_100_64 {
        let _ = Command::new("netsh")
            .args([
                "advfirewall",
                "firewall",
                "delete",
                "rule",
                &format!("name={FINEDESK_PAIRING_BRIDGE_RULE_NAME}"),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status();

        let remote_ip_arg = if plan.allow_lan_in_pairing_bridge_fw {
            "remoteip=100.64.0.0/10,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16"
        } else {
            "remoteip=100.64.0.0/10"
        };

        let fw = Command::new("netsh")
            .args([
                "advfirewall",
                "firewall",
                "add",
                "rule",
                &format!("name={FINEDESK_PAIRING_BRIDGE_RULE_NAME}"),
                "dir=in",
                "action=allow",
                "protocol=TCP",
                "localport=47995",
                remote_ip_arg,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status();

        match fw {
            Ok(s) if s.success() => {
                if plan.allow_lan_in_pairing_bridge_fw {
                    logs.push("已放行仅限 Tailscale 与私有局域网（RFC1918）的配对/传文件端口 47995（严禁公网访问）".into());
                } else {
                    logs.push("已放行仅限 Tailscale (100.64.0.0/10) 的内网自动配对端口 47995".into());
                }
            }
            _ => {
                all_ok = false;
                logs.push("配置内网配对端口防火墙规则失败".into());
            }
        }
    }

    // 7b. Piggyback Windows Firewall allow rule for FineDesk's embedded Moonlight.exe (zero extra UAC)
    //     so users never get interrupted by a Windows Security Defender Firewall prompt on first run.
    if all_ok && !plan.remove_finedesk_firewall_rules {
        let candidate_ml_exe: Option<PathBuf> = plan
            .allow_moonlight_firewall_exe_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| {
                let fallback = crate::engines::installer::default_moonlight_runtime_dir()
                    .join("Moonlight.exe");
                fallback.is_file().then_some(fallback)
            });

        if let Some(ml_exe) = candidate_ml_exe {
            let _ = Command::new("netsh")
                .args([
                    "advfirewall",
                    "firewall",
                    "delete",
                    "rule",
                    &format!("name={FINEDESK_MOONLIGHT_RULE_NAME}"),
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .status();

            let program_arg = format!("program={}", ml_exe.to_string_lossy());
            let fw = Command::new("netsh")
                .args([
                    "advfirewall",
                    "firewall",
                    "add",
                    "rule",
                    &format!("name={FINEDESK_MOONLIGHT_RULE_NAME}"),
                    "dir=in",
                    "action=allow",
                    &program_arg,
                    "profile=private,public",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
            if fw.is_ok_and(|s| s.success()) {
                logs.push("已预置超清画面引擎（Moonlight.exe）防火墙放行规则，免除系统安全弹窗".into());
            }
        }
    }

    // 8. Zero-residue cleanup / rollback: restore latest sunshine.conf.bak.*
    if all_ok && plan.restore_sunshine_conf_from_latest_bak {
        match find_latest_sunshine_conf_backup(&resolved_conf) {
            Some(latest_bak) => match fs::copy(&latest_bak, &resolved_conf) {
                Ok(_) => {
                    let bak_s = latest_bak.to_string_lossy().into_owned();
                    backup_path = Some(bak_s.clone());
                    logs.push(format!("已从最近备份还原 sunshine.conf: {bak_s}"));
                    if !plan.stop_sunshine_service {
                        let _ = Command::new("net")
                            .args(["stop", "SunshineService"])
                            .creation_flags(CREATE_NO_WINDOW)
                            .status();
                        std::thread::sleep(Duration::from_millis(800));
                        let _ = Command::new("net")
                            .args(["start", "SunshineService"])
                            .creation_flags(CREATE_NO_WINDOW)
                            .status();
                    }
                }
                Err(e) => {
                    all_ok = false;
                    logs.push(format!("还原 sunshine.conf 备份失败: {e}"));
                }
            },
            None => {
                logs.push("未找到 FineDesk 写入的 sunshine.conf.bak.* 备份，已保持原配置不动".into());
            }
        }
    }

    // 9. Remove all FineDesk-created Windows Firewall rules (zero residue)
    if all_ok && plan.remove_finedesk_firewall_rules {
        for rule_name in [
            FINEDESK_PAIRING_BRIDGE_RULE_NAME,
            FINEDESK_RDP_RULE_NAME,
            FINEDESK_MOONLIGHT_RULE_NAME,
        ] {
            let _ = Command::new("netsh")
                .args([
                    "advfirewall",
                    "firewall",
                    "delete",
                    "rule",
                    &format!("name={rule_name}"),
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
        logs.push("已彻底清理 FineDesk 创建的全部防火墙规则（47995、3389 与画面引擎）".into());
    }

    // 10. Optional stop SunshineService when user disables host mode
    if all_ok && plan.stop_sunshine_service {
        let _ = Command::new("net")
            .args(["stop", "SunshineService"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        logs.push("已停止本机后台被控引擎服务（SunshineService）".into());
    }

    // 11. Optional FineDeskService SCM lifecycle action (InstallAndStart / Start / Stop / Uninstall / Repair)
    if all_ok {
        if let Some(action) = plan.finedesk_service_action {
            match std::env::current_exe() {
                Ok(exe_path) => match apply_service_action(action, &exe_path) {
                    Ok(probe) => {
                        logs.push(format!(
                            "FineDeskService 操作完成（{action:?}，当前状态: {}，自动启动: {}）",
                            probe.current_state, probe.start_type_auto
                        ));
                    }
                    Err(e) => {
                        all_ok = false;
                        logs.push(format!("执行 FineDeskService 操作（{action:?}）失败: {e}"));
                    }
                },
                Err(e) => {
                    all_ok = false;
                    logs.push(format!("获取当前 FineDesk 可执行路径失败: {e}"));
                }
            }
        }
    }

    // 12. Optional disable Windows Fast Startup (`HiberbootEnabled = 0`) for reliable WoL S5 wake
    if all_ok && plan.disable_fast_startup_hiberboot {
        match disable_windows_fast_startup_hiberboot() {
            Ok(()) => logs.push("已禁用 Windows 快速启动（HiberbootEnabled = 0），保障关机态远程唤醒（WoL）".into()),
            Err(e) => {
                all_ok = false;
                logs.push(format!("禁用 Windows 快速启动失败: {e}"));
            }
        }
    }

    // 13. Optional verified one-click self-update installer execution (with SHA-256 re-check & service stop/restart)
    if all_ok {
        if let Some(ref upd) = plan.elevated_update_install {
            let (upd_ok, upd_logs) = execute_elevated_update_install(upd);
            logs.extend(upd_logs);
            if !upd_ok {
                all_ok = false;
            }
            schedule_self_delete_on_reboot_if_detached_helper();
        }
    }

    let res = ElevatedApplyResult {
        success: all_ok,
        logs,
        backup_path,
    };

    if let Ok(json) = serde_json::to_string_pretty(&res) {
        let _ = fs::write(&plan.status_output_path, json);
    }

    res
}

pub fn verify_file_sha256_hex(path: &Path, expected_sha256: &str) -> Result<String, String> {
    let expected = expected_sha256.trim();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("更新安装包预期 SHA-256 校验值格式无效（必须为 64 位十六进制）".into());
    }
    if !path.is_file() {
        return Err(format!("更新安装包文件不存在: {}", path.display()));
    }
    let mut file = fs::File::open(path)
        .map_err(|e| format!("打开更新安装包失败（{}）: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取更新安装包计算 SHA-256 失败: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex::encode(hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(format!(
            "安全拦截：安装包 SHA-256 校验不匹配（预期 {}，实测 {}），已中止安装",
            expected.to_ascii_lowercase(),
            actual
        ));
    }
    Ok(actual)
}

fn wait_for_process_exit(pid: u32, timeout: Duration) {
    if pid == 0 {
        return;
    }
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        return;
    };
    let wait_ms = timeout.as_millis().min(u32::MAX as u128) as u32;
    unsafe {
        let _ = WaitForSingleObject(handle, wait_ms);
        let _ = CloseHandle(handle);
    }
}

fn disable_windows_fast_startup_hiberboot() -> Result<(), String> {
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Power"),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if status.is_err() {
        return Err(format!("打开电源策略注册表项失败: {status:?}"));
    }
    let val: u32 = 0;
    let bytes = val.to_le_bytes();
    let set_res = unsafe {
        RegSetValueExW(
            hkey,
            w!("HiberbootEnabled"),
            Some(0),
            REG_DWORD,
            Some(&bytes),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if set_res.is_err() {
        return Err(format!("写入 HiberbootEnabled=0 失败: {set_res:?}"));
    }
    Ok(())
}

pub fn execute_elevated_update_install_with<FWait, FStop, FRun, FStart, FRelaunch>(
    spec: &ElevatedUpdateInstall,
    wait_pid: FWait,
    stop_service: FStop,
    run_installer: FRun,
    start_service: FStart,
    relaunch_app: FRelaunch,
) -> (bool, Vec<String>)
where
    FWait: FnOnce(u32, Duration),
    FStop: FnOnce() -> Result<(), String>,
    FRun: FnOnce(&Path, &[String]) -> Result<i32, String>,
    FStart: FnOnce() -> Result<(), String>,
    FRelaunch: FnOnce(&Path) -> Result<(), String>,
{
    let mut logs = Vec::new();
    let installer_path = PathBuf::from(spec.installer_path.trim());

    // 1. Strict pre-execution SHA-256 re-verification (TOCTOU guard)
    match verify_file_sha256_hex(&installer_path, &spec.expected_sha256) {
        Ok(digest) => {
            logs.push(format!("安装包 SHA-256 提权前复核通过（{}）", &digest[..16]));
        }
        Err(e) => {
            logs.push(e);
            return (false, logs);
        }
    }

    // 2. Wait up to 8s for Tray UI PID to exit cleanly so files are unlocked
    if let Some(pid) = spec.wait_for_pid {
        wait_pid(pid, Duration::from_secs(8));
        logs.push(format!("已等待旧版桌面进程（PID {pid}）退出"));
    }

    // 3. Stop FineDeskService before overwriting binaries if requested
    if spec.stop_service_before_install {
        match stop_service() {
            Ok(()) => logs.push("已停止 FineDeskService 以解除文件占用".into()),
            Err(e) => {
                logs.push(format!("停止 FineDeskService 失败: {e}"));
                return (false, logs);
            }
        }
    }

    // 4. Execute verified installer
    match run_installer(&installer_path, &spec.silent_args) {
        Ok(code) => {
            logs.push(format!("静默更新安装器执行完成（退出码 {code}）"));
        }
        Err(e) => {
            logs.push(format!("执行静默更新安装器失败: {e}"));
            if spec.start_service_after_install {
                let _ = start_service();
            }
            return (false, logs);
        }
    }

    // 5. Restart FineDeskService if requested
    let mut all_ok = true;
    if spec.start_service_after_install {
        match start_service() {
            Ok(()) => logs.push("已重新启动 FineDeskService 守护服务".into()),
            Err(e) => {
                all_ok = false;
                logs.push(format!("升级后重启 FineDeskService 失败: {e}"));
            }
        }
    }

    // 6. Relaunch updated FineDesk main window visibly (even if service restart warned)
    if let Some(ref relaunch) = spec.relaunch_exe_path {
        let p = Path::new(relaunch.trim());
        if !relaunch.trim().is_empty() {
            match relaunch_app(p) {
                Ok(()) => logs.push(format!("已拉起新版 FineDesk 主窗口: {}", p.display())),
                Err(e) => logs.push(format!("拉起新版 FineDesk 提示: {e}")),
            }
        }
    }

    (all_ok, logs)
}

pub fn build_installer_command_spec(installer_path: &Path, args: &[String]) -> (String, Vec<String>) {
    let is_msi = installer_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("msi"));
    if is_msi {
        let mut full_args = vec!["/i".to_string(), installer_path.to_string_lossy().into_owned()];
        full_args.extend(args.iter().cloned());
        ("msiexec.exe".to_string(), full_args)
    } else {
        (installer_path.to_string_lossy().into_owned(), args.to_vec())
    }
}

/// Format the command line passed to `CreateProcessWithTokenW` when relaunching FineDesk
/// after an update. An empty `arg` launches the visible main window directly (no `--minimized`).
pub fn format_relaunch_command_line(exe_path: &Path, arg: &str) -> String {
    let trimmed = arg.trim();
    if trimmed.is_empty() {
        format!("\"{}\"", exe_path.to_string_lossy())
    } else {
        format!("\"{}\" {trimmed}", exe_path.to_string_lossy())
    }
}

fn try_relaunch_de_elevated_via_shell_token(exe_path: &Path, arg: &str) -> Result<(), String> {
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(
            process_handle: *mut std::ffi::c_void,
            desired_access: u32,
            token_handle: *mut *mut std::ffi::c_void,
        ) -> i32;
        fn DuplicateTokenEx(
            existing_token: *mut std::ffi::c_void,
            desired_access: u32,
            token_attributes: *const std::ffi::c_void,
            impersonation_level: u32,
            token_type: u32,
            new_token: *mut *mut std::ffi::c_void,
        ) -> i32;
        fn CreateProcessWithTokenW(
            token: *mut std::ffi::c_void,
            logon_flags: u32,
            application_name: *const u16,
            command_line: *mut u16,
            creation_flags: u32,
            environment: *const std::ffi::c_void,
            current_directory: *const u16,
            startup_info: *const STARTUPINFOW,
            process_information: *mut PROCESS_INFORMATION,
        ) -> i32;
    }

    const TOKEN_DUPLICATE: u32 = 0x0002;
    const TOKEN_QUERY: u32 = 0x0008;
    const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
    const SECURITY_IMPERSONATION: u32 = 2;
    const TOKEN_PRIMARY: u32 = 1;

    let shell_hwnd = unsafe { GetShellWindow() };
    if shell_hwnd.0.is_null() {
        return Err("未找到桌面 Shell 窗口".into());
    }
    let mut shell_pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(shell_hwnd, Some(&mut shell_pid));
    }
    if shell_pid == 0 {
        return Err("无法获取桌面 Shell 进程 PID".into());
    }

    let shell_proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, shell_pid) }
        .map_err(|e| format!("打开桌面 Shell 进程失败: {e}"))?;

    let mut shell_token: *mut std::ffi::c_void = std::ptr::null_mut();
    let open_tok_ok = unsafe {
        OpenProcessToken(
            shell_proc.0,
            TOKEN_DUPLICATE | TOKEN_QUERY,
            &mut shell_token,
        )
    };
    unsafe {
        let _ = CloseHandle(shell_proc);
    }
    if open_tok_ok == 0 || shell_token.is_null() {
        return Err("获取桌面 Shell 令牌失败".into());
    }

    let mut primary_token: *mut std::ffi::c_void = std::ptr::null_mut();
    let dup_ok = unsafe {
        DuplicateTokenEx(
            shell_token,
            MAXIMUM_ALLOWED,
            std::ptr::null(),
            SECURITY_IMPERSONATION,
            TOKEN_PRIMARY,
            &mut primary_token,
        )
    };
    unsafe {
        let _ = CloseHandle(HANDLE(shell_token));
    }
    if dup_ok == 0 || primary_token.is_null() {
        return Err("复制桌面用户主令牌失败".into());
    }

    let exe_w = to_wide_null(&exe_path.to_string_lossy());
    let mut cmd_w = to_wide_null(&format_relaunch_command_line(exe_path, arg));
    let cwd_w = exe_path
        .parent()
        .map(|p| to_wide_null(&p.to_string_lossy()));
    let cwd_ptr = cwd_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());

    // Explicitly pass SW_SHOWNORMAL so the relaunched GUI never inherits the hidden
    // startup state (`SW_HIDE`) of the detached elevated updater helper.
    let si = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESHOWWINDOW,
        wShowWindow: SW_SHOWNORMAL.0 as u16,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();
    let created = unsafe {
        CreateProcessWithTokenW(
            primary_token,
            0,
            exe_w.as_ptr(),
            cmd_w.as_mut_ptr(),
            0,
            std::ptr::null(),
            cwd_ptr,
            &si,
            &mut pi,
        )
    };
    unsafe {
        let _ = CloseHandle(HANDLE(primary_token));
        if created != 0 {
            if !pi.hThread.is_invalid() {
                let _ = CloseHandle(pi.hThread);
            }
            if !pi.hProcess.is_invalid() {
                let _ = CloseHandle(pi.hProcess);
            }
        }
    }
    if created == 0 {
        return Err("CreateProcessWithTokenW 启动降权进程失败".into());
    }
    Ok(())
}

fn execute_elevated_update_install(spec: &ElevatedUpdateInstall) -> (bool, Vec<String>) {
    execute_elevated_update_install_with(
        spec,
        wait_for_process_exit,
        || stop_finedesk_service().map(|_| ()),
        |installer_path, args| {
            let (program, full_args) = build_installer_command_spec(installer_path, args);
            let status = Command::new(&program)
                .args(&full_args)
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .map_err(|e| format!("启动安装器失败: {e}"))?;
            let code = status.code().unwrap_or(-1);
            if status.success() || code == 3010 {
                Ok(code)
            } else {
                Err(format!("安装器返回非零退出码 {code}"))
            }
        },
        || start_finedesk_service().map(|_| ()),
        |relaunch| {
            if !relaunch.is_file() {
                return Err(format!("可执行文件不存在: {}", relaunch.display()));
            }
            // Launch the updated main window visibly (without `--minimized`) under the
            // interactive desktop user's standard token, falling back to direct spawn.
            if try_relaunch_de_elevated_via_shell_token(relaunch, "").is_ok() {
                return Ok(());
            }
            Command::new(relaunch)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("启动新版应用失败: {e}"))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_sunshine_exe_from_parent_of_config_dir() {
        let conf = Path::new(r"C:\Program Files\Sunshine\config\sunshine.conf");
        let exe = resolve_sunshine_exe_from_conf(conf);
        assert_eq!(exe, PathBuf::from(r"C:\Program Files\Sunshine\sunshine.exe"));
    }

    #[test]
    fn deserializes_legacy_plan_json_without_m2_fields() {
        let legacy = r#"{
            "sunshine_config_path": null,
            "sync_refresh_rate": true,
            "use_nvenc": true,
            "restart_sunshine_service": false,
            "enable_scoped_rdp_100_64": false,
            "enable_pairing_bridge_fw_100_64": true,
            "status_output_path": "C:\\Temp\\out.json"
        }"#;
        let parsed: ElevatedApplyPlan = serde_json::from_str(legacy).unwrap();
        assert!(parsed.install_sunshine_msi_path.is_none());
        assert!(parsed.install_tailscale_msi_path.is_none());
        assert!(parsed.tailscale_auth_key.is_none());
        assert!(parsed.reset_sunshine_creds.is_none());
        assert!(!parsed.apply_optimal_sunshine_config);
        assert!(parsed.enable_pairing_bridge_fw_100_64);
        assert!(!parsed.restore_sunshine_conf_from_latest_bak);
        assert!(!parsed.remove_finedesk_firewall_rules);
        assert!(!parsed.stop_sunshine_service);
    }

    #[test]
    fn picks_chronologically_latest_sunshine_conf_backup() {
        let tmp = std::env::temp_dir().join(format!("finedesk_bak_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let conf = tmp.join("sunshine.conf");
        fs::write(&conf, "cur").unwrap();
        fs::write(tmp.join("sunshine.conf.bak.20261202_100000"), "old").unwrap();
        fs::write(tmp.join("sunshine.conf.bak.20261203_143000"), "newest").unwrap();
        fs::write(tmp.join("sunshine.conf.bak.20261203_090000"), "mid").unwrap();

        let latest = find_latest_sunshine_conf_backup(&conf).unwrap();
        assert!(latest
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .ends_with("20261203_143000"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn deserializes_legacy_plan_without_r1_r2_r3_fields_and_roundtrips_new_fields() {
        let legacy = r#"{
            "sync_refresh_rate": false,
            "use_nvenc": false,
            "restart_sunshine_service": false,
            "enable_scoped_rdp_100_64": false,
            "status_output_path": "C:\\Temp\\out.json"
        }"#;
        let parsed: ElevatedApplyPlan = serde_json::from_str(legacy).unwrap();
        assert!(parsed.finedesk_service_action.is_none());
        assert!(!parsed.disable_fast_startup_hiberboot);
        assert!(parsed.elevated_update_install.is_none());
        assert!(parsed.allow_moonlight_firewall_exe_path.is_none());

        let with_r1 = ElevatedApplyPlan {
            allow_moonlight_firewall_exe_path: Some(r"D:\FineDeskApp\finedesk-runtime\moonlight\Moonlight.exe".into()),
            finedesk_service_action: Some(ServiceInstallAction::InstallAndStart),
            disable_fast_startup_hiberboot: true,
            elevated_update_install: Some(ElevatedUpdateInstall {
                installer_path: r"D:\Updates\FineDesk_0.2.0_x64-setup.exe".into(),
                expected_sha256: "a".repeat(64),
                silent_args: vec!["/S".into()],
                wait_for_pid: Some(1234),
                stop_service_before_install: true,
                start_service_after_install: true,
                relaunch_exe_path: Some(r"D:\FineDesk\FineDesk.exe".into()),
            }),
            status_output_path: r"D:\Temp\out.json".into(),
            ..Default::default()
        };
        let json = serde_json::to_string(&with_r1).unwrap();
        let back: ElevatedApplyPlan = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.finedesk_service_action,
            Some(ServiceInstallAction::InstallAndStart)
        );
        assert!(back.disable_fast_startup_hiberboot);
        assert_eq!(back.elevated_update_install.unwrap().silent_args, vec!["/S"]);
    }

    #[test]
    fn elevated_update_install_verifies_sha256_and_aborts_on_mismatch() {
        let tmp = std::env::temp_dir().join(format!("finedesk_uac_upd_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let installer = tmp.join("setup.exe");
        let payload = b"synthetic-finedesk-installer-bytes";
        fs::write(&installer, payload).unwrap();

        let mut hasher = Sha256::new();
        hasher.update(payload);
        let good_sha = hex::encode(hasher.finalize());

        // Tampered / mismatched hash must abort BEFORE stopping service or launching installer
        let mut called_stop = false;
        let mut called_run = false;
        let bad_spec = ElevatedUpdateInstall {
            installer_path: installer.to_string_lossy().into_owned(),
            expected_sha256: "0".repeat(64),
            silent_args: vec!["/S".into()],
            wait_for_pid: Some(999),
            stop_service_before_install: true,
            start_service_after_install: true,
            relaunch_exe_path: None,
        };
        let (ok_bad, logs_bad) = execute_elevated_update_install_with(
            &bad_spec,
            |_, _| {},
            || {
                called_stop = true;
                Ok(())
            },
            |_, _| {
                called_run = true;
                Ok(0)
            },
            || Ok(()),
            |_| Ok(()),
        );
        assert!(!ok_bad);
        assert!(!called_stop);
        assert!(!called_run);
        assert!(logs_bad.iter().any(|l| l.contains("SHA-256")));

        // Matching hash executes full ordered sequence
        let events = std::cell::RefCell::new(Vec::new());
        let good_spec = ElevatedUpdateInstall {
            installer_path: installer.to_string_lossy().into_owned(),
            expected_sha256: good_sha,
            silent_args: vec!["/S".into()],
            wait_for_pid: Some(555),
            stop_service_before_install: true,
            start_service_after_install: true,
            relaunch_exe_path: Some(r"D:\FineDesk\FineDesk.exe".into()),
        };
        let (ok_good, _) = execute_elevated_update_install_with(
            &good_spec,
            |pid, _| events.borrow_mut().push(format!("wait:{pid}")),
            || {
                events.borrow_mut().push("stop".into());
                Ok(())
            },
            |p, args| {
                events.borrow_mut().push(format!(
                    "run:{}:{:?}",
                    p.file_name().unwrap().to_string_lossy(),
                    args
                ));
                Ok(0)
            },
            || {
                events.borrow_mut().push("start".into());
                Ok(())
            },
            |p| {
                events.borrow_mut().push(format!("relaunch:{}", p.display()));
                Ok(())
            },
        );
        assert!(ok_good);
        assert_eq!(
            *events.borrow(),
            vec![
                "wait:555",
                "stop",
                "run:setup.exe:[\"/S\"]",
                "start",
                r"relaunch:D:\FineDesk\FineDesk.exe",
            ]
        );

        let (msi_prog, msi_args) = build_installer_command_spec(
            Path::new(r"D:\Updates\FineDesk_0.2.0.MSI"),
            &["/qn".into(), "/norestart".into()],
        );
        assert_eq!(msi_prog, "msiexec.exe");
        assert_eq!(
            msi_args,
            vec!["/i", r"D:\Updates\FineDesk_0.2.0.MSI", "/qn", "/norestart"]
        );

        let (exe_prog, exe_args) = build_installer_command_spec(
            Path::new(r"D:\Updates\FineDesk_0.2.0_x64-setup.exe"),
            &["/S".into()],
        );
        assert_eq!(exe_prog, r"D:\Updates\FineDesk_0.2.0_x64-setup.exe");
        assert_eq!(exe_args, vec!["/S"]);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detached_updater_helper_stages_outside_install_dir_and_prunes_stale_helpers() {
        let root = std::env::temp_dir().join(format!(
            "finedesk_detached_helper_test_{}",
            std::process::id()
        ));
        let install_dir = root.join("install");
        let temp_dir = root.join("temp");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&install_dir).unwrap();
        fs::create_dir_all(&temp_dir).unwrap();

        let source_exe = install_dir.join("finedesk-app.exe");
        fs::write(&source_exe, b"FAKE-PE-BINARY-V020").unwrap();
        let stale_helper = temp_dir.join(format!("{DETACHED_UPDATER_HELPER_PREFIX}999_1.exe"));
        fs::write(&stale_helper, b"OLD-HELPER").unwrap();

        let staged = stage_detached_elevated_helper(&source_exe, &temp_dir, 4242, 1700000000)
            .expect("detached helper should stage cleanly");

        assert!(staged.is_file());
        assert_eq!(staged.parent(), Some(temp_dir.as_path()));
        assert_ne!(staged.parent(), source_exe.parent());
        assert_eq!(fs::read(&staged).unwrap(), b"FAKE-PE-BINARY-V020");
        assert!(
            !stale_helper.exists(),
            "stale helper from prior update should be pruned"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn format_shell_execute_args_quotes_spaces_and_preserves_flags() {
        let formatted = format_shell_execute_args(&[
            "/i".to_string(),
            r"C:\Users\Test User\Downloads\FineDesk Setup.msi".to_string(),
            "/qn".to_string(),
            "/norestart".to_string(),
        ]);
        assert_eq!(
            formatted,
            r#"/i "C:\Users\Test User\Downloads\FineDesk Setup.msi" /qn /norestart"#
        );

        assert_eq!(format_shell_execute_args(&["/S".to_string()]), "/S");
    }

    #[test]
    fn format_relaunch_command_line_opens_visible_window_when_arg_empty() {
        let exe = Path::new(r"D:\FineDeskApp\finedesk-app.exe");
        assert_eq!(
            format_relaunch_command_line(exe, ""),
            r#""D:\FineDeskApp\finedesk-app.exe""#
        );
        assert_eq!(
            format_relaunch_command_line(exe, "   "),
            r#""D:\FineDeskApp\finedesk-app.exe""#
        );
        assert_eq!(
            format_relaunch_command_line(exe, "--minimized"),
            r#""D:\FineDeskApp\finedesk-app.exe" --minimized"#
        );
    }

    #[test]
    fn elevated_update_install_still_relaunches_main_window_if_service_restart_fails() {
        let tmp = std::env::temp_dir().join(format!(
            "finedesk_uac_relaunch_on_svc_err_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let installer = tmp.join("setup.exe");
        let payload = b"synthetic-finedesk-installer-bytes-v022";
        fs::write(&installer, payload).unwrap();

        let mut hasher = Sha256::new();
        hasher.update(payload);
        let good_sha = hex::encode(hasher.finalize());

        let mut relaunched = None;
        let spec = ElevatedUpdateInstall {
            installer_path: installer.to_string_lossy().into_owned(),
            expected_sha256: good_sha,
            silent_args: vec!["/S".into()],
            wait_for_pid: Some(777),
            stop_service_before_install: true,
            start_service_after_install: true,
            relaunch_exe_path: Some(r"D:\FineDeskApp\finedesk-app.exe".into()),
        };
        let (ok, logs) = execute_elevated_update_install_with(
            &spec,
            |_, _| {},
            || Ok(()),
            |_, _| Ok(0),
            || Err("mock service start warning".into()),
            |p| {
                relaunched = Some(p.to_path_buf());
                Ok(())
            },
        );

        assert!(!ok, "service restart warning should still surface as ok=false");
        assert_eq!(
            relaunched.as_deref(),
            Some(Path::new(r"D:\FineDeskApp\finedesk-app.exe")),
            "updated FineDesk main window must still relaunch after installer succeeds"
        );
        assert!(logs.iter().any(|l| l.contains("已拉起新版 FineDesk 主窗口")));

        let _ = fs::remove_dir_all(&tmp);
    }
}
