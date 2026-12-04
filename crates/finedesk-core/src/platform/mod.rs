#[cfg(windows)]
pub mod windows;

use crate::model::{
    DisplayModeInfo, GpuAdapterInfo, ProxyAuditStatus, RdpAuditStatus, SunshineServiceStatus,
};

pub const RECOMMENDED_CLASH_SNIPPET: &str = r#"# FineDesk 推荐 Clash / Mihomo TUN 避让覆写片段
dns:
  fake-ip-filter:
    - "+.tailscale.com"
    - "+.tailscale.io"

tun:
  route-exclude-address:
    - 100.64.0.0/10

rules:
  - PROCESS-NAME,tailscaled.exe,DIRECT
  - PROCESS-NAME,tailscale.exe,DIRECT
  - PROCESS-NAME,sunshine.exe,DIRECT
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamHotkey {
    SwitchMonitor1,
    SwitchMonitor2,
    ToggleFullscreen,
    ToggleStatsOverlay,
    QuitStream,
}

pub fn probe_gpus() -> Vec<GpuAdapterInfo> {
    #[cfg(windows)]
    {
        windows::gpu::probe_gpus()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub fn probe_displays() -> Vec<DisplayModeInfo> {
    #[cfg(windows)]
    {
        windows::display::probe_displays()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub async fn probe_sunshine_service() -> SunshineServiceStatus {
    #[cfg(windows)]
    {
        windows::service::probe_sunshine_service().await
    }
    #[cfg(not(windows))]
    {
        SunshineServiceStatus {
            installed: false,
            service_running: false,
            service_binary_path: None,
            real_config_path: None,
            config_exists: false,
            ports_open: vec![],
            all_required_ports_open: false,
        }
    }
}

pub fn probe_proxy_environment() -> ProxyAuditStatus {
    #[cfg(windows)]
    {
        windows::proxy::probe_proxy_environment()
    }
    #[cfg(not(windows))]
    {
        ProxyAuditStatus {
            proxy_process_detected: vec![],
            tailscale_dns_ip: None,
            fake_ip_hijack_detected: false,
            recommended_rules_snippet: RECOMMENDED_CLASH_SNIPPET.to_string(),
        }
    }
}

pub fn probe_rdp_status() -> RdpAuditStatus {
    #[cfg(windows)]
    {
        windows::firewall::probe_rdp_status()
    }
    #[cfg(not(windows))]
    {
        RdpAuditStatus {
            enabled_in_registry: false,
            port_3389_listening: false,
            scoped_firewall_rule_present: false,
            reboot_hint_needed: false,
        }
    }
}

pub fn probe_pairing_bridge_firewall_rule() -> bool {
    #[cfg(windows)]
    {
        windows::firewall::check_pairing_bridge_firewall_rule()
    }
    #[cfg(not(windows))]
    {
        true
    }
}

pub fn probe_pairing_bridge_firewall_scope() -> String {
    #[cfg(windows)]
    {
        match windows::firewall::check_pairing_bridge_firewall_scope() {
            windows::firewall::BridgeFirewallScope::None => "none".to_string(),
            windows::firewall::BridgeFirewallScope::TailscaleOnly => "tailscale_only".to_string(),
            windows::firewall::BridgeFirewallScope::TailscaleAndLan => "tailscale_and_lan".to_string(),
        }
    }
    #[cfg(not(windows))]
    {
        "tailscale_and_lan".to_string()
    }
}

pub fn detect_local_lan_ipv4s() -> Vec<String> {
    #[cfg(windows)]
    {
        windows::network::detect_local_lan_ipv4s()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub fn is_sunshine_udp_stream_active() -> bool {
    #[cfg(windows)]
    {
        windows::network::is_sunshine_udp_stream_active()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn pick_local_file_dialog(title: &str) -> Option<String> {
    #[cfg(windows)]
    {
        windows::dialog::pick_local_file_dialog(title)
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        None
    }
}

pub fn pick_local_files_dialog(title: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        windows::dialog::pick_local_files_dialog(title)
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        Vec::new()
    }
}

pub fn pick_local_folder_dialog(title: &str) -> Option<String> {
    #[cfg(windows)]
    {
        windows::dialog::pick_local_folder_dialog(title)
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        None
    }
}

pub fn configure_overlay_window_native(hwnd_raw: isize) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::overlay_win32::configure_overlay_hwnd(hwnd_raw)
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd_raw;
        Ok(())
    }
}

pub fn raise_overlay_topmost(hwnd_raw: isize) {
    #[cfg(windows)]
    {
        windows::overlay_win32::raise_overlay_topmost(hwnd_raw);
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd_raw;
    }
}

pub fn poll_physical_stream_hotkey() -> Option<&'static str> {
    #[cfg(windows)]
    {
        windows::overlay_win32::poll_physical_stream_hotkey()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn get_cursor_position() -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        windows::overlay_win32::get_cursor_pos()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn send_stream_hotkey(hotkey: StreamHotkey) -> Result<(), String> {
    send_stream_hotkey_to_pid(None, hotkey)
}

pub fn send_stream_hotkey_to_pid(
    target_pid: Option<u32>,
    hotkey: StreamHotkey,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::overlay_win32::send_stream_hotkey_to_pid(target_pid, hotkey)
    }
    #[cfg(not(windows))]
    {
        let _ = (target_pid, hotkey);
        Err("Hotkey injection is not yet implemented on this OS".to_string())
    }
}

pub fn close_window_by_pid(pid: u32) -> bool {
    #[cfg(windows)]
    {
        windows::overlay_win32::close_window_by_pid(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}

pub fn rebrand_window_by_pid(pid: u32, title: &str) -> bool {
    #[cfg(windows)]
    {
        windows::overlay_win32::rebrand_window_by_pid(pid, title)
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, title);
        false
    }
}

pub fn hide_windows_by_pid(pid: u32) -> usize {
    #[cfg(windows)]
    {
        windows::overlay_win32::hide_windows_by_pid(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        0
    }
}

pub fn encrypt_local_secret(plaintext: &str) -> Result<String, String> {
    #[cfg(windows)]
    {
        windows::dpapi::dpapi_encrypt_string(plaintext)
    }
    #[cfg(not(windows))]
    {
        Ok(plaintext.to_string())
    }
}

pub fn decrypt_local_secret(stored: &str) -> Result<(String, bool), String> {
    #[cfg(windows)]
    {
        windows::dpapi::dpapi_decrypt_string(stored)
    }
    #[cfg(not(windows))]
    {
        Ok((stored.to_string(), false))
    }
}

pub fn is_encrypted_local_secret(stored: &str) -> bool {
    #[cfg(windows)]
    {
        stored.starts_with(windows::dpapi::DPAPI_PREFIX)
    }
    #[cfg(not(windows))]
    {
        let _ = stored;
        false
    }
}

pub fn random_secret_alphanumeric(len: usize) -> String {
    #[cfg(windows)]
    {
        windows::dpapi::csprng_alphanumeric(len)
    }
    #[cfg(not(windows))]
    {
        let mut out = String::with_capacity(len);
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(123456789);
        const CHARSET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
        for i in 0..len {
            let idx = ((seed >> ((i % 16) * 4)) as usize + i * 17) % CHARSET.len();
            out.push(CHARSET[idx] as char);
        }
        out
    }
}

pub fn random_six_digits() -> String {
    #[cfg(windows)]
    {
        windows::dpapi::csprng_six_digits()
    }
    #[cfg(not(windows))]
    {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64 ^ (d.as_secs() << 7))
            .unwrap_or(529183);
        format!("{:06}", (nanos % 900_000) + 100_000)
    }
}
