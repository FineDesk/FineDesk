use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::Path;

use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
};
use windows::core::{PCWSTR, w};

use crate::engines::sunshine::{
    SUNSHINE_REQUIRED_PORTS, probe_sunshine_ports, resolve_real_config_path,
};
use crate::model::SunshineServiceStatus;

fn read_registry_string(subkey: PCWSTR, value_name: PCWSTR) -> Option<String> {
    let mut hkey = HKEY::default();
    let status = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey, Some(0), KEY_READ, &mut hkey) };
    if status.is_err() {
        return None;
    }

    let mut data_type = REG_VALUE_TYPE::default();
    let mut byte_len = 0u32;
    let query_size = unsafe {
        RegQueryValueExW(
            hkey,
            value_name,
            None,
            Some(&mut data_type),
            None,
            Some(&mut byte_len),
        )
    };
    if query_size.is_err() || byte_len == 0 {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        return None;
    }

    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let query_val = unsafe {
        RegQueryValueExW(
            hkey,
            value_name,
            None,
            Some(&mut data_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut byte_len),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if query_val.is_err() {
        return None;
    }

    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(
        OsString::from_wide(&buf[..len])
            .to_string_lossy()
            .trim()
            .to_string(),
    )
}

fn query_sunshine_service_running() -> (bool, bool) {
    let scm = match unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) } {
        Ok(h) => h,
        Err(_) => return (false, false),
    };

    let svc = match unsafe { OpenServiceW(scm, w!("SunshineService"), SERVICE_QUERY_STATUS) } {
        Ok(h) => h,
        Err(_) => {
            unsafe {
                let _ = CloseServiceHandle(scm);
            }
            return (false, false);
        }
    };

    let mut status = SERVICE_STATUS::default();
    let running = unsafe { QueryServiceStatus(svc, &mut status).is_ok() }
        && status.dwCurrentState == SERVICE_RUNNING;

    unsafe {
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);
    }
    (true, running)
}

pub async fn probe_sunshine_service() -> SunshineServiceStatus {
    let (svc_exists, service_running) = query_sunshine_service_running();
    let image_path = read_registry_string(
        w!(r"SYSTEM\CurrentControlSet\Services\SunshineService"),
        w!("ImagePath"),
    );

    let installed = svc_exists || image_path.is_some();
    let real_config_path = image_path
        .as_deref()
        .map(resolve_real_config_path)
        .or_else(|| {
            let default_cfg = Path::new(r"C:\Program Files\Sunshine\config\sunshine.conf");
            default_cfg.exists().then(|| default_cfg.to_path_buf())
        });

    let config_exists = real_config_path.as_deref().is_some_and(Path::exists);
    let ports_open = probe_sunshine_ports().await;
    let all_required_ports_open = ports_open.len() == SUNSHINE_REQUIRED_PORTS.len();

    SunshineServiceStatus {
        installed,
        service_running,
        service_binary_path: image_path,
        real_config_path: real_config_path.map(|p| p.to_string_lossy().into_owned()),
        config_exists,
        ports_open,
        all_required_ports_open,
    }
}
