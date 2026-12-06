use std::fs;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{PCWSTR, w};

use crate::engines::sunshine::{
    SunshineConfigOptions, merge_optimal_sunshine_conf, resolve_real_config_path,
    set_sunshine_conf_key_only,
};
use crate::platform::windows::firewall::{
    FINEDESK_PAIRING_BRIDGE_RULE_NAME, FINEDESK_RDP_RULE_NAME,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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
        Ok(code)
    } else {
        Err(format!("msiexec 静默安装返回错误码 {code}"))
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
    if all_ok && plan.enable_pairing_bridge_fw_100_64 {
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
        for rule_name in [FINEDESK_PAIRING_BRIDGE_RULE_NAME, FINEDESK_RDP_RULE_NAME] {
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
        logs.push("已彻底清理 FineDesk 创建的全部内网防火墙规则（47995 与 3389）".into());
    }

    // 10. Optional stop SunshineService when user disables host mode
    if all_ok && plan.stop_sunshine_service {
        let _ = Command::new("net")
            .args(["stop", "SunshineService"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        logs.push("已停止本机后台被控引擎服务（SunshineService）".into());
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
}
