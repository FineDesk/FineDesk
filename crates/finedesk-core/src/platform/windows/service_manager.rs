use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use windows::Win32::Foundation::{
    ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE,
};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW,
    QueryServiceConfigW, QueryServiceStatus, RegisterServiceCtrlHandlerExW, SC_ACTION,
    SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE,
    SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS,
    SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, SERVICE_CONTINUE_PENDING, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL,
    SERVICE_FAILURE_ACTIONS_FLAG, SERVICE_FAILURE_ACTIONSW, SERVICE_PAUSE_PENDING,
    SERVICE_PAUSED, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOP,
    SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    SetServiceStatus, StartServiceCtrlDispatcherW, StartServiceW,
};
use windows::core::{PCWSTR, PWSTR, w};

pub const FINEDESK_SERVICE_NAME: &str = "FineDeskService";
pub const FINEDESK_SERVICE_DISPLAY_NAME: &str = "FineDesk Unattended Host Guard Service";
pub const FINEDESK_SERVICE_DESCRIPTION: &str =
    "Keeps FineDesk core channel, Sunshine, and Tailscale ready before Windows login.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceInstallAction {
    InstallAndStart,
    Start,
    Stop,
    Uninstall,
    Repair,
}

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

struct ScHandleGuard(SC_HANDLE);

impl Drop for ScHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseServiceHandle(self.0);
            }
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn wide_ptr_to_string(ptr: PWSTR) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    unsafe {
        let mut len = 0usize;
        while *ptr.0.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr.0, len);
        let text = OsString::from_wide(slice)
            .to_string_lossy()
            .trim()
            .to_string();
        if text.is_empty() { None } else { Some(text) }
    }
}

pub fn format_service_image_path(exe_path: &Path) -> String {
    let exe = exe_path.to_string_lossy();
    format!("\"{exe}\" --service")
}

pub fn extract_service_exe_path(image_path: &str) -> String {
    let trimmed = image_path.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or(rest).trim().to_string()
    } else {
        trimmed
            .split_whitespace()
            .next()
            .unwrap_or(trimmed)
            .trim()
            .to_string()
    }
}

pub fn service_command_matches_exe(image_path: &str, exe_path: &Path) -> bool {
    let reg_exe = extract_service_exe_path(image_path);
    if reg_exe.is_empty() {
        return false;
    }
    let cur = exe_path.to_string_lossy();
    let has_service_flag = image_path
        .split_whitespace()
        .any(|tok| tok.eq_ignore_ascii_case("--service"));
    has_service_flag && reg_exe.eq_ignore_ascii_case(cur.trim())
}

fn service_state_label(state: u32) -> &'static str {
    if state == SERVICE_RUNNING.0 {
        "running"
    } else if state == SERVICE_STOPPED.0 {
        "stopped"
    } else if state == SERVICE_START_PENDING.0 {
        "start_pending"
    } else if state == SERVICE_STOP_PENDING.0 {
        "stop_pending"
    } else if state == SERVICE_PAUSED.0 || state == SERVICE_PAUSE_PENDING.0 || state == SERVICE_CONTINUE_PENDING.0 {
        "unknown"
    } else {
        "unknown"
    }
}

fn query_service_config_info(svc: SC_HANDLE) -> (bool, Option<String>) {
    let mut bytes_needed = 0u32;
    let first = unsafe { QueryServiceConfigW(svc, None, 0, &mut bytes_needed) };
    if first.is_ok() {
        return (false, None);
    }
    if bytes_needed == 0 {
        return (false, None);
    }
    let mut buf = vec![0u8; bytes_needed as usize];
    let cfg_ptr = buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
    let ok = unsafe { QueryServiceConfigW(svc, Some(cfg_ptr), bytes_needed, &mut bytes_needed) };
    if ok.is_err() {
        return (false, None);
    }
    let cfg = unsafe { &*cfg_ptr };
    let start_type_auto = cfg.dwStartType == SERVICE_AUTO_START;
    let binary_path = wide_ptr_to_string(cfg.lpBinaryPathName);
    (start_type_auto, binary_path)
}

pub fn probe_finedesk_service() -> WindowsServiceProbe {
    let current_exe = std::env::current_exe().unwrap_or_default();
    let not_installed = WindowsServiceProbe {
        service_name: FINEDESK_SERVICE_NAME.to_string(),
        installed: false,
        running: false,
        current_state: "not_installed".to_string(),
        start_type_auto: false,
        binary_path: None,
        matches_current_exe: false,
    };

    let Ok(scm_raw) = (unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) })
    else {
        return not_installed;
    };
    let scm = ScHandleGuard(scm_raw);

    let svc_raw = match unsafe {
        OpenServiceW(
            scm.0,
            w!("FineDeskService"),
            SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG,
        )
    } {
        Ok(h) => h,
        Err(err) => {
            if err.code() == ERROR_SERVICE_DOES_NOT_EXIST.into() {
                return not_installed;
            }
            // Fallback: try status-only in case config query is restricted
            match unsafe { OpenServiceW(scm.0, w!("FineDeskService"), SERVICE_QUERY_STATUS) } {
                Ok(h) => h,
                Err(_) => return not_installed,
            }
        }
    };
    let svc = ScHandleGuard(svc_raw);

    let mut status = SERVICE_STATUS::default();
    let (running, current_state) = if unsafe { QueryServiceStatus(svc.0, &mut status) }.is_ok() {
        let state_num = status.dwCurrentState.0;
        (
            status.dwCurrentState == SERVICE_RUNNING,
            service_state_label(state_num).to_string(),
        )
    } else {
        (false, "unknown".to_string())
    };

    let (start_type_auto, binary_path) = query_service_config_info(svc.0);
    let matches_current_exe = binary_path
        .as_deref()
        .is_some_and(|bp| !current_exe.as_os_str().is_empty() && service_command_matches_exe(bp, &current_exe));

    WindowsServiceProbe {
        service_name: FINEDESK_SERVICE_NAME.to_string(),
        installed: true,
        running,
        current_state,
        start_type_auto,
        binary_path,
        matches_current_exe,
    }
}

fn configure_service_description_and_recovery(svc: SC_HANDLE) -> Result<(), String> {
    let mut desc_w = to_wide_null(FINEDESK_SERVICE_DESCRIPTION);
    let desc = SERVICE_DESCRIPTIONW {
        lpDescription: PWSTR(desc_w.as_mut_ptr()),
    };
    unsafe {
        ChangeServiceConfig2W(
            svc,
            SERVICE_CONFIG_DESCRIPTION,
            Some((&desc as *const SERVICE_DESCRIPTIONW) as *const _),
        )
        .map_err(|e| format!("设置 FineDeskService 服务描述失败: {e}"))?;
    }

    let mut actions = [
        SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 5_000,
        },
        SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 10_000,
        },
        SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 30_000,
        },
    ];
    let failure_actions = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 86_400,
        lpRebootMsg: PWSTR::null(),
        lpCommand: PWSTR::null(),
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
    };
    unsafe {
        ChangeServiceConfig2W(
            svc,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            Some((&failure_actions as *const SERVICE_FAILURE_ACTIONSW) as *const _),
        )
        .map_err(|e| format!("设置 FineDeskService 崩溃自动重启策略失败: {e}"))?;
    }

    let flag = SERVICE_FAILURE_ACTIONS_FLAG {
        fFailureActionsOnNonCrashFailures: true.into(),
    };
    let _ = unsafe {
        ChangeServiceConfig2W(
            svc,
            SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
            Some((&flag as *const SERVICE_FAILURE_ACTIONS_FLAG) as *const _),
        )
    };

    Ok(())
}

fn wait_for_service_state(svc: SC_HANDLE, desired_state: u32, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        let mut status = SERVICE_STATUS::default();
        unsafe { QueryServiceStatus(svc, &mut status) }
            .map_err(|e| format!("查询 FineDeskService 状态失败: {e}"))?;
        if status.dwCurrentState.0 == desired_state {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "等待 FineDeskService 进入目标状态超时（当前状态: {}）",
                service_state_label(status.dwCurrentState.0)
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn install_and_start_finedesk_service(exe_path: &Path) -> Result<WindowsServiceProbe, String> {
    if !exe_path.is_file() {
        return Err(format!(
            "安装系统服务失败，可执行文件不存在: {}",
            exe_path.display()
        ));
    }
    let image_path = format_service_image_path(exe_path);
    let image_w = to_wide_null(&image_path);
    let svc_name_w = to_wide_null(FINEDESK_SERVICE_NAME);
    let display_name_w = to_wide_null(FINEDESK_SERVICE_DISPLAY_NAME);

    let scm_raw = unsafe {
        OpenSCManagerW(
            PCWSTR::null(),
            PCWSTR::null(),
            SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE,
        )
    }
    .map_err(|e| format!("打开 Windows 服务管理器失败（需要管理员权限）: {e}"))?;
    let scm = ScHandleGuard(scm_raw);

    let svc = match unsafe { OpenServiceW(scm.0, PCWSTR(svc_name_w.as_ptr()), SERVICE_ALL_ACCESS) } {
        Ok(existing) => {
            let guard = ScHandleGuard(existing);
            unsafe {
                ChangeServiceConfigW(
                    guard.0,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(image_w.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    w!("LocalSystem"),
                    PCWSTR::null(),
                    PCWSTR(display_name_w.as_ptr()),
                )
                .map_err(|e| format!("更新 FineDeskService 配置失败: {e}"))?;
            }
            guard
        }
        Err(_) => {
            let created = unsafe {
                CreateServiceW(
                    scm.0,
                    PCWSTR(svc_name_w.as_ptr()),
                    PCWSTR(display_name_w.as_ptr()),
                    SERVICE_ALL_ACCESS,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(image_w.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    w!("LocalSystem"),
                    PCWSTR::null(),
                )
            }
            .map_err(|e| format!("创建 FineDeskService 系统服务失败: {e}"))?;
            ScHandleGuard(created)
        }
    };

    configure_service_description_and_recovery(svc.0)?;

    let start_res = unsafe { StartServiceW(svc.0, None) };
    if let Err(err) = start_res {
        if err.code() != ERROR_SERVICE_ALREADY_RUNNING.into() {
            return Err(format!("启动 FineDeskService 失败: {err}"));
        }
    }
    wait_for_service_state(svc.0, SERVICE_RUNNING.0, Duration::from_secs(15))?;
    Ok(probe_finedesk_service())
}

pub fn start_finedesk_service() -> Result<WindowsServiceProbe, String> {
    let scm_raw = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
        .map_err(|e| format!("打开 Windows 服务管理器失败: {e}"))?;
    let scm = ScHandleGuard(scm_raw);

    let svc_raw = unsafe {
        OpenServiceW(
            scm.0,
            w!("FineDeskService"),
            SERVICE_START | SERVICE_QUERY_STATUS,
        )
    }
    .map_err(|e| format!("FineDeskService 未安装或无法访问: {e}"))?;
    let svc = ScHandleGuard(svc_raw);

    if let Err(err) = unsafe { StartServiceW(svc.0, None) } {
        if err.code() != ERROR_SERVICE_ALREADY_RUNNING.into() {
            return Err(format!("启动 FineDeskService 失败: {err}"));
        }
    }
    wait_for_service_state(svc.0, SERVICE_RUNNING.0, Duration::from_secs(15))?;
    Ok(probe_finedesk_service())
}

pub fn stop_finedesk_service() -> Result<WindowsServiceProbe, String> {
    let scm_raw = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
        .map_err(|e| format!("打开 Windows 服务管理器失败: {e}"))?;
    let scm = ScHandleGuard(scm_raw);

    let svc_raw = match unsafe {
        OpenServiceW(
            scm.0,
            w!("FineDeskService"),
            SERVICE_STOP | SERVICE_QUERY_STATUS,
        )
    } {
        Ok(h) => h,
        Err(err) if err.code() == ERROR_SERVICE_DOES_NOT_EXIST.into() => {
            return Ok(probe_finedesk_service());
        }
        Err(err) => return Err(format!("打开 FineDeskService 失败: {err}")),
    };
    let svc = ScHandleGuard(svc_raw);

    let mut status = SERVICE_STATUS::default();
    let mut already_inactive = false;
    if let Err(err) = unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut status) } {
        if err.code() == ERROR_SERVICE_NOT_ACTIVE.into() {
            already_inactive = true;
        } else {
            return Err(format!("停止 FineDeskService 失败: {err}"));
        }
    }
    if !already_inactive {
        wait_for_service_state(svc.0, SERVICE_STOPPED.0, Duration::from_secs(15))?;
    }
    Ok(probe_finedesk_service())
}

pub fn uninstall_finedesk_service() -> Result<WindowsServiceProbe, String> {
    let _ = stop_finedesk_service();

    let scm_raw = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
        .map_err(|e| format!("打开 Windows 服务管理器失败: {e}"))?;
    let scm = ScHandleGuard(scm_raw);

    let svc_raw = match unsafe {
        OpenServiceW(
            scm.0,
            w!("FineDeskService"),
            SERVICE_ALL_ACCESS,
        )
    } {
        Ok(h) => h,
        Err(err) if err.code() == ERROR_SERVICE_DOES_NOT_EXIST.into() => {
            return Ok(probe_finedesk_service());
        }
        Err(err) => return Err(format!("打开 FineDeskService 失败: {err}")),
    };
    let svc = ScHandleGuard(svc_raw);

    unsafe { DeleteService(svc.0) }
        .map_err(|e| format!("卸载 FineDeskService 失败: {e}"))?;
    drop(svc);
    drop(scm);

    for _ in 0..20 {
        let p = probe_finedesk_service();
        if !p.installed {
            return Ok(p);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Ok(probe_finedesk_service())
}

pub fn apply_service_action(
    action: ServiceInstallAction,
    exe_path: &Path,
) -> Result<WindowsServiceProbe, String> {
    match action {
        ServiceInstallAction::InstallAndStart => install_and_start_finedesk_service(exe_path),
        ServiceInstallAction::Start => start_finedesk_service(),
        ServiceInstallAction::Stop => stop_finedesk_service(),
        ServiceInstallAction::Uninstall => uninstall_finedesk_service(),
        ServiceInstallAction::Repair => {
            let _ = stop_finedesk_service();
            install_and_start_finedesk_service(exe_path)
        }
    }
}

// ---------------------------------------------------------------------------
// SCM Service Dispatcher (`--service` Session 0 entry point)
// ---------------------------------------------------------------------------

type ServiceMainFn = Box<dyn FnOnce(watch::Receiver<bool>) + Send + 'static>;

struct ScmRuntimeState {
    service_main: Option<ServiceMainFn>,
    status_handle: Option<SERVICE_STATUS_HANDLE>,
    stop_tx: Option<watch::Sender<bool>>,
    current_state: u32,
}

unsafe impl Send for ScmRuntimeState {}

static SCM_RUNTIME: OnceLock<Mutex<ScmRuntimeState>> = OnceLock::new();

fn scm_runtime() -> &'static Mutex<ScmRuntimeState> {
    SCM_RUNTIME.get_or_init(|| {
        Mutex::new(ScmRuntimeState {
            service_main: None,
            status_handle: None,
            stop_tx: None,
            current_state: SERVICE_STOPPED.0,
        })
    })
}

fn report_scm_status(handle: SERVICE_STATUS_HANDLE, state: u32, exit_code: u32, wait_hint_ms: u32) {
    let controls = if state == SERVICE_RUNNING.0 {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
    } else {
        0
    };
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE(state),
        dwControlsAccepted: controls,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: if state == SERVICE_START_PENDING.0 || state == SERVICE_STOP_PENDING.0 {
            1
        } else {
            0
        },
        dwWaitHint: wait_hint_ms,
    };
    unsafe {
        let _ = SetServiceStatus(handle, &status);
    }
    if let Ok(mut rt) = scm_runtime().lock() {
        rt.current_state = state;
    }
}

unsafe extern "system" fn finedesk_service_ctrl_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut std::ffi::c_void,
    _context: *mut std::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            let (handle_opt, stop_tx_opt) = {
                let Ok(rt) = scm_runtime().lock() else {
                    return 0;
                };
                (rt.status_handle, rt.stop_tx.clone())
            };
            if let Some(handle) = handle_opt {
                report_scm_status(handle, SERVICE_STOP_PENDING.0, 0, 5_000);
            }
            if let Some(tx) = stop_tx_opt {
                let _ = tx.send(true);
            }
            0
        }
        SERVICE_CONTROL_INTERROGATE => 0,
        _ => 120, // ERROR_CALL_NOT_IMPLEMENTED
    }
}

unsafe extern "system" fn finedesk_service_main(_argc: u32, _argv: *mut PWSTR) {
    let Ok(handle) = (unsafe {
        RegisterServiceCtrlHandlerExW(
            w!("FineDeskService"),
            Some(finedesk_service_ctrl_handler),
            None,
        )
    }) else {
        return;
    };

    let (stop_tx, stop_rx) = watch::channel(false);
    let main_fn_opt = {
        let Ok(mut rt) = scm_runtime().lock() else {
            return;
        };
        rt.status_handle = Some(handle);
        rt.stop_tx = Some(stop_tx);
        rt.service_main.take()
    };

    report_scm_status(handle, SERVICE_START_PENDING.0, 0, 5_000);
    report_scm_status(handle, SERVICE_RUNNING.0, 0, 0);

    if let Some(main_fn) = main_fn_opt {
        main_fn(stop_rx);
    }

    report_scm_status(handle, SERVICE_STOPPED.0, 0, 0);
}

/// Start Windows SCM service control dispatcher for `FineDeskService` (`--service`).
/// `service_main` receives a `watch::Receiver<bool>` that flips to `true` on SCM STOP/SHUTDOWN.
pub fn run_scm_service_dispatcher<F>(service_main: F) -> Result<(), String>
where
    F: FnOnce(watch::Receiver<bool>) + Send + 'static,
{
    {
        let mut rt = scm_runtime()
            .lock()
            .map_err(|_| "SCM 运行时锁异常".to_string())?;
        rt.service_main = Some(Box::new(service_main));
    }

    let mut svc_name_w = to_wide_null(FINEDESK_SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(svc_name_w.as_mut_ptr()),
            lpServiceProc: Some(finedesk_service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];

    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }
        .map_err(|e| format!("启动 FineDeskService SCM 调度器失败（请勿直接交互式运行 --service）: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn formats_and_matches_service_image_path() {
        let exe = PathBuf::from(r"D:\Program Files\FineDesk\FineDesk.exe");
        let img = format_service_image_path(&exe);
        assert_eq!(img, r#""D:\Program Files\FineDesk\FineDesk.exe" --service"#);

        assert!(service_command_matches_exe(&img, &exe));
        assert!(service_command_matches_exe(
            &img,
            &PathBuf::from(r"d:\program files\finedesk\finedesk.exe")
        ));
        assert!(!service_command_matches_exe(
            r#""D:\Program Files\FineDesk\FineDesk.exe" --minimized"#,
            &exe
        ));
        assert!(!service_command_matches_exe(
            r#""C:\Other\FineDesk.exe" --service"#,
            &exe
        ));
    }

    #[test]
    fn probes_finedesk_service_safely_without_uac() {
        let probe = probe_finedesk_service();
        assert_eq!(probe.service_name, FINEDESK_SERVICE_NAME);
        assert!(!probe.current_state.is_empty());
        if !probe.installed {
            assert!(!probe.running);
            assert_eq!(probe.current_state, "not_installed");
        }
    }

    #[test]
    fn service_install_action_serializes_snake_case() {
        assert_eq!(
            serde_json::to_string(&ServiceInstallAction::InstallAndStart).unwrap(),
            r#""install_and_start""#
        );
        assert_eq!(
            serde_json::from_str::<ServiceInstallAction>(r#""repair""#).unwrap(),
            ServiceInstallAction::Repair
        );
    }
}
