use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use finedesk_core::engines::daemon::{
    DaemonConfigSnapshot, DaemonIpcClient, DaemonRuntimeStatus, probe_daemon_status_default,
};
use finedesk_core::platform::AutoStartStatus;
#[cfg(windows)]
use finedesk_core::platform::windows::service_manager::{
    FINEDESK_SERVICE_NAME, ServiceInstallAction, WindowsServiceProbe, probe_finedesk_service,
};
#[cfg(windows)]
use finedesk_core::platform::windows::uac::{
    ElevatedApplyPlan, ElevatedApplyResult, launch_self_elevated,
};

use crate::state::AppState;

#[cfg(not(windows))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceInstallAction {
    InstallAndStart,
    Start,
    Stop,
    Uninstall,
    Repair,
}

#[cfg(not(windows))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowsServiceProbe {
    pub service_name: String,
    pub installed: bool,
    pub running: bool,
    pub current_state: String,
    pub start_type_auto: bool,
    pub binary_path: Option<String>,
    pub matches_current_exe: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonCombinedStatusView {
    pub service: WindowsServiceProbe,
    pub autostart: AutoStartStatus,
    pub daemon_ipc_reachable: bool,
    pub daemon_runtime: Option<DaemonRuntimeStatus>,
    /// `"daemon"` | `"tray_ui"` | `"standalone_tray"` | `"offline"`
    pub bridge_owner: String,
    pub tray_bridge_listening: bool,
    pub prelogin_guard_summary: String,
}

pub fn build_daemon_config_snapshot(state: &AppState) -> DaemonConfigSnapshot {
    crate::build_full_daemon_config_snapshot(state)
}

fn summarize_prelogin_guard(
    service: &WindowsServiceProbe,
    runtime: Option<&DaemonRuntimeStatus>,
) -> String {
    if let Some(rt) = runtime {
        match (rt.sunshine_guard_ok, rt.tailscale_guard_ok) {
            (true, true) => "锁屏前守卫就绪：Sunshine 与 Tailscale（--unattended）均正常".into(),
            (true, false) => format!("Sunshine 已守护；Tailscale 待就绪（{}）", rt.tailscale_guard_detail),
            (false, true) => format!("Tailscale 已守护；Sunshine 待就绪（{}）", rt.sunshine_guard_detail),
            (false, false) => format!(
                "守卫巡检中：{}；{}",
                rt.sunshine_guard_detail, rt.tailscale_guard_detail
            ),
        }
    } else if service.installed && service.running {
        "系统服务运行中，正在建立本地控制 IPC 连接...".into()
    } else if service.installed {
        "系统服务已安装但当前未启动，锁屏/未登录态暂不具备守护能力".into()
    } else {
        "尚未安装 Session 0 系统服务（当前仅登录桌面后由托盘自启）".into()
    }
}

#[tauri::command]
pub async fn get_daemon_service_status(app: AppHandle) -> Result<DaemonCombinedStatusView, String> {
    let (service, autostart) = tokio::task::spawn_blocking(|| {
        #[cfg(windows)]
        let svc = probe_finedesk_service();
        #[cfg(not(windows))]
        let svc = WindowsServiceProbe {
            service_name: "FineDeskService".into(),
            installed: false,
            running: false,
            current_state: "not_installed".into(),
            start_type_auto: false,
            binary_path: None,
            matches_current_exe: false,
        };
        let auto = finedesk_core::platform::probe_windows_autostart();
        (svc, auto)
    })
    .await
    .map_err(|e| format!("查询系统服务状态任务异常: {e}"))?;

    let mut daemon_runtime = probe_daemon_status_default().await;
    let daemon_ipc_reachable = daemon_runtime.is_some();

    let mut tray_bridge_listening = {
        let st = app.state::<AppState>();
        st.bridge_listen_ip
            .lock()
            .ok()
            .is_some_and(|g| g.is_some())
    };

    // Self-heal: if Session 0 daemon is reachable and still holds `:47995` while Tray UI
    // isn't listening (e.g., daemon restarted or came up after Tray UI), re-trigger handover.
    if !tray_bridge_listening
        && daemon_runtime
            .as_ref()
            .is_some_and(|rt| rt.bridge_owner == "daemon")
    {
        crate::ensure_tailscale_bridge_started(app.clone());
        tokio::time::sleep(Duration::from_millis(650)).await;
        daemon_runtime = probe_daemon_status_default().await;
        tray_bridge_listening = {
            let st = app.state::<AppState>();
            st.bridge_listen_ip
                .lock()
                .ok()
                .is_some_and(|g| g.is_some())
        };
    }

    let bridge_owner = if let Some(ref rt) = daemon_runtime {
        if rt.bridge_owner == "daemon" || rt.bridge_owner == "tray_ui" {
            rt.bridge_owner.clone()
        } else if tray_bridge_listening {
            "standalone_tray".to_string()
        } else {
            "offline".to_string()
        }
    } else if tray_bridge_listening {
        "standalone_tray".to_string()
    } else {
        "offline".to_string()
    };

    let prelogin_guard_summary = summarize_prelogin_guard(&service, daemon_runtime.as_ref());

    Ok(DaemonCombinedStatusView {
        service,
        autostart,
        daemon_ipc_reachable,
        daemon_runtime,
        bridge_owner,
        tray_bridge_listening,
        prelogin_guard_summary,
    })
}

#[tauri::command]
pub async fn set_windows_service_daemon(
    app: AppHandle,
    action: ServiceInstallAction,
) -> Result<DaemonCombinedStatusView, String> {
    #[cfg(windows)]
    {
        let tmp = std::env::temp_dir();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let plan_path = tmp.join(format!("finedesk_svc_plan_{}_{}.json", std::process::id(), stamp));
        let out_path = tmp.join(format!("finedesk_svc_out_{}_{}.json", std::process::id(), stamp));

        let plan = ElevatedApplyPlan {
            finedesk_service_action: Some(action),
            status_output_path: out_path.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let raw = serde_json::to_string_pretty(&plan)
            .map_err(|e| format!("序列化系统服务操作计划失败: {e}"))?;
        std::fs::write(&plan_path, raw)
            .map_err(|e| format!("写入系统服务操作计划失败: {e}"))?;

        if let Err(err) = launch_self_elevated(&plan_path) {
            let _ = std::fs::remove_file(&plan_path);
            return Err(err);
        }

        let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
        let elevated_res: ElevatedApplyResult = loop {
            if out_path.is_file() {
                if let Ok(text) = std::fs::read_to_string(&out_path) {
                    if let Ok(parsed) = serde_json::from_str::<ElevatedApplyResult>(&text) {
                        let _ = std::fs::remove_file(&out_path);
                        break parsed;
                    }
                }
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = std::fs::remove_file(&plan_path);
                return Err(format!("等待 {FINEDESK_SERVICE_NAME} 提权操作完成超时（45 秒）"));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        };

        if !elevated_res.success {
            return Err(format!(
                "{FINEDESK_SERVICE_NAME} 操作失败：\n{}",
                elevated_res.logs.join("\n")
            ));
        }

        let service_started = matches!(
            action,
            ServiceInstallAction::InstallAndStart
                | ServiceInstallAction::Start
                | ServiceInstallAction::Repair
        );
        if service_started {
            let snapshot = {
                let st = app.state::<AppState>();
                build_daemon_config_snapshot(&st)
            };
            for _ in 0..16 {
                if let Ok(client) = DaemonIpcClient::default_local() {
                    if client.sync_config(&snapshot).await.is_ok() {
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }

        crate::sync_tray_daemon_bridge_after_service_action(&app, service_started).await;
        get_daemon_service_status(app).await
    }
    #[cfg(not(windows))]
    {
        let _ = (app, action);
        Err("Windows 系统守护服务仅支持 Windows 平台。".into())
    }
}

#[tauri::command]
pub async fn sync_daemon_service_config(app: AppHandle) -> Result<(), String> {
    let snapshot = {
        let st = app.state::<AppState>();
        build_daemon_config_snapshot(&st)
    };
    let client = DaemonIpcClient::default_local()
        .map_err(|e| format!("无法连接 Session 0 守护服务 IPC（请确认服务已启动）: {e}"))?;
    client.sync_config(&snapshot).await?;
    Ok(())
}
