use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{PCWSTR, w};

use crate::engines::sunshine::{SunshineConfigOptions, merge_optimal_sunshine_conf};
use crate::platform::windows::firewall::FINEDESK_RDP_RULE_NAME;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElevatedApplyPlan {
    pub sunshine_config_path: Option<String>,
    pub sync_refresh_rate: bool,
    pub use_nvenc: bool,
    pub restart_sunshine_service: bool,
    pub enable_scoped_rdp_100_64: bool,
    #[serde(default)]
    pub enable_pairing_bridge_fw_100_64: bool,
    pub status_output_path: String,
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
            "UAC 提权请求被取消或启动失败（ShellExecuteW 返回码: {}）",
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
            return ElevatedApplyResult {
                success: false,
                logs: vec![format!("解析部署计划 JSON 失败: {e}")],
                backup_path: None,
            };
        }
    };

    let mut all_ok = true;

    // 1. Backup and write optimal sunshine.conf
    if let Some(cfg_str) = &plan.sunshine_config_path {
        let cfg_path = PathBuf::from(cfg_str);
        if let Some(parent) = cfg_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let existing = fs::read_to_string(&cfg_path).unwrap_or_default();
        if cfg_path.exists() {
            let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
            let bak = cfg_path.with_extension(format!("conf.bak.{stamp}"));
            match fs::copy(&cfg_path, &bak) {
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
            match fs::write(&cfg_path, merged) {
                Ok(_) => {
                    logs.push(format!("已写入优化后的 sunshine.conf（变更 {} 项）", diffs.len()));
                }
                Err(e) => {
                    all_ok = false;
                    logs.push(format!("写入 sunshine.conf 失败: {e}"));
                }
            }
        }
    }

    // 2. Restart SunshineService cleanly if requested
    if all_ok && plan.restart_sunshine_service {
        let _ = Command::new("net")
            .args(["stop", "SunshineService"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        let start_status = Command::new("net")
            .args(["start", "SunshineService"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        match start_status {
            Ok(s) if s.success() => logs.push("已重启 SunshineService（编码器探测需 15-25 秒）".into()),
            Ok(s) => {
                all_ok = false;
                logs.push(format!("启动 SunshineService 返回非零状态: {s}"));
            }
            Err(e) => {
                all_ok = false;
                logs.push(format!("重启 SunshineService 异常: {e}"));
            }
        }
    }

    // 3. Strictly scoped emergency RDP rule (ONLY 100.64.0.0/10)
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

        // Remove any previous FineDesk rule and re-create strictly locked to Tailscale CGNAT range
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
                logs.push("已启用仅限 100.64.0.0/10 入站的应急 RDP 防火墙规则（未强杀 TermService）".into());
            }
            _ => {
                all_ok = false;
                logs.push("配置应急 RDP 防火墙规则失败".into());
            }
        }
    }

    // 4. Strictly scoped FineDesk pairing bridge rule (ONLY 100.64.0.0/10 TCP 47995)
    if all_ok && plan.enable_pairing_bridge_fw_100_64 {
        let _ = Command::new("netsh")
            .args([
                "advfirewall",
                "firewall",
                "delete",
                "rule",
                "name=FineDesk-PairingBridge-TailscaleOnly",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status();

        let fw = Command::new("netsh")
            .args([
                "advfirewall",
                "firewall",
                "add",
                "rule",
                "name=FineDesk-PairingBridge-TailscaleOnly",
                "dir=in",
                "action=allow",
                "protocol=TCP",
                "localport=47995",
                "remoteip=100.64.0.0/10",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status();

        match fw {
            Ok(s) if s.success() => {
                logs.push("已放行仅限 Tailscale (100.64.0.0/10) 的内网自动配对端口 47995".into());
            }
            _ => {
                all_ok = false;
                logs.push("配置内网配对端口防火墙规则失败".into());
            }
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
