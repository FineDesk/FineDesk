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
    SwitchMonitor3,
    SwitchMonitor4,
    SwitchMonitor5,
    SwitchMonitor6,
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

pub fn count_active_displays() -> u8 {
    #[cfg(windows)]
    {
        windows::display::count_active_displays()
    }
    #[cfg(not(windows))]
    {
        1
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DisplaySyncResult {
    pub changed: bool,
    pub device_name: Option<String>,
    pub applied_width: Option<u32>,
    pub applied_height: Option<u32>,
    pub applied_refresh_hz: Option<u32>,
    pub message: String,
}

pub fn sync_secondary_display_mode(
    monitor_index: u8,
    target_width: u32,
    target_height: u32,
    target_fps: u32,
) -> Result<DisplaySyncResult, String> {
    #[cfg(windows)]
    {
        windows::display::sync_secondary_display_mode(
            monitor_index,
            target_width,
            target_height,
            target_fps,
        )
        .map(|o| DisplaySyncResult {
            changed: o.changed,
            device_name: o.device_name,
            applied_width: o.applied_width,
            applied_height: o.applied_height,
            applied_refresh_hz: o.applied_refresh_hz,
            message: o.message,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (monitor_index, target_width, target_height, target_fps);
        Ok(DisplaySyncResult {
            changed: false,
            device_name: None,
            applied_width: None,
            applied_height: None,
            applied_refresh_hz: None,
            message: "当前平台暂不支持副屏分辨率自动匹配".into(),
        })
    }
}

pub fn restore_all_synced_displays() -> usize {
    #[cfg(windows)]
    {
        windows::display::restore_all_synced_displays()
    }
    #[cfg(not(windows))]
    {
        0
    }
}

pub fn has_synced_displays() -> bool {
    #[cfg(windows)]
    {
        windows::display::has_synced_displays()
    }
    #[cfg(not(windows))]
    {
        false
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
            tun_route_hijack_detected: false,
            tun_interface_ip: None,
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

pub fn dpapi_encrypt_machine_string(plaintext: &str) -> Result<String, String> {
    #[cfg(windows)]
    {
        windows::dpapi::dpapi_encrypt_machine_string(plaintext)
    }
    #[cfg(not(windows))]
    {
        Ok(plaintext.to_string())
    }
}

pub fn dpapi_decrypt_machine_string(stored: &str) -> Result<(String, bool), String> {
    #[cfg(windows)]
    {
        windows::dpapi::dpapi_decrypt_machine_string(stored)
    }
    #[cfg(not(windows))]
    {
        Ok((stored.to_string(), false))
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

pub fn fill_random_bytes(buf: &mut [u8]) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::dpapi::fill_csprng_bytes(buf)
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        let mut f = std::fs::File::open("/dev/urandom")
            .map_err(|e| format!("打开系统随机源失败: {e}"))?;
        f.read_exact(buf)
            .map_err(|e| format!("读取系统随机源失败: {e}"))
    }
}

pub fn random_eight_digits() -> Result<String, String> {
    #[cfg(windows)]
    {
        windows::dpapi::csprng_eight_digits()
    }
    #[cfg(not(windows))]
    {
        const MODULUS: u32 = 100_000_000;
        const LIMIT: u32 = (u32::MAX / MODULUS) * MODULUS;
        let mut bytes = [0u8; 4];
        loop {
            fill_random_bytes(&mut bytes)?;
            let val = u32::from_le_bytes(bytes);
            if val < LIMIT {
                return Ok(format!("{:08}", val % MODULUS));
            }
        }
    }
}

pub fn clipboard_sequence_number() -> u32 {
    #[cfg(windows)]
    {
        windows::clipboard::clipboard_sequence_number()
    }
    #[cfg(not(windows))]
    {
        0
    }
}

pub fn read_clipboard_text_readonly() -> Result<Option<String>, ()> {
    #[cfg(windows)]
    {
        windows::clipboard::read_clipboard_text_readonly()
    }
    #[cfg(not(windows))]
    {
        Ok(None)
    }
}

pub fn read_clipboard_text_sync() -> Result<Option<String>, ()> {
    #[cfg(windows)]
    {
        windows::clipboard::read_clipboard_text_sync()
    }
    #[cfg(not(windows))]
    {
        Ok(None)
    }
}

pub fn write_clipboard_text(text: &str) -> Result<u32, String> {
    #[cfg(windows)]
    {
        windows::clipboard::write_clipboard_text(text)
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        Err("剪贴板同步目前仅支持 Windows。".to_string())
    }
}

pub fn extract_tailscale_auth_key(text: &str) -> Option<String> {
    #[cfg(windows)]
    {
        windows::clipboard::extract_tailscale_auth_key(text)
    }
    #[cfg(not(windows))]
    {
        if text.len() > 512 {
            return None;
        }
        let trimmed = text.trim();
        if trimmed.starts_with("tskey-auth-")
            && (20..=256).contains(&trimmed.len())
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            Some(trimmed.to_string())
        } else {
            None
        }
    }
}

pub fn inject_unicode_text(text: &str, press_enter: bool) -> Result<usize, String> {
    #[cfg(windows)]
    {
        windows::overlay_win32::inject_unicode_text(text, press_enter)
    }
    #[cfg(not(windows))]
    {
        let _ = (text, press_enter);
        Err("免驱动远程文字注入目前仅支持 Windows 被控端。".to_string())
    }
}

pub fn trigger_windows_voice_typing() -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::overlay_win32::trigger_windows_voice_typing()
    }
    #[cfg(not(windows))]
    {
        Err("系统原生语音键入（Win+H）仅支持 Windows 客户端。".to_string())
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AudioEnvironmentStatus {
    pub default_playback_name: Option<String>,
    pub playback_hijacked_by: Option<String>,
    pub default_capture_name: Option<String>,
    pub virtual_mic_render_name: Option<String>,
    pub virtual_mic_capture_name: Option<String>,
    pub virtual_mic_ready: bool,
    pub default_mic_is_virtual: bool,
}

pub const VBCABLE_OFFICIAL_ZIP_FILENAME: &str = "VBCABLE_Driver_Pack46.zip";
pub const VBCABLE_OFFICIAL_ZIP_SHA256: &str =
    "bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90";
pub const VBCABLE_OFFICIAL_ZIP_URL: &str =
    "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip";
pub const VBCABLE_OFFICIAL_PAGE_URL: &str = "https://vb-audio.com/Cable/";

pub fn probe_audio_environment() -> AudioEnvironmentStatus {
    #[cfg(windows)]
    {
        let st = windows::audio_mic::probe_audio_environment();
        AudioEnvironmentStatus {
            default_playback_name: st.default_playback_name,
            playback_hijacked_by: st.playback_hijacked_by,
            default_capture_name: st.default_capture_name,
            virtual_mic_render_name: st.virtual_mic_render_name,
            virtual_mic_capture_name: st.virtual_mic_capture_name,
            virtual_mic_ready: st.virtual_mic_ready,
            default_mic_is_virtual: st.default_mic_is_virtual,
        }
    }
    #[cfg(not(windows))]
    {
        AudioEnvironmentStatus {
            default_playback_name: None,
            playback_hijacked_by: None,
            default_capture_name: None,
            virtual_mic_render_name: None,
            virtual_mic_capture_name: None,
            virtual_mic_ready: false,
            default_mic_is_virtual: false,
        }
    }
}

pub fn run_client_mic_capture<F>(
    stop_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    on_frame: F,
) -> Result<(), String>
where
    F: FnMut(&[u8], u8) -> Result<(), String>,
{
    #[cfg(windows)]
    {
        windows::audio_mic::run_client_mic_capture(stop_flag, on_frame)
    }
    #[cfg(not(windows))]
    {
        let _ = (stop_flag, on_frame);
        Err("实时麦克风透传目前仅支持 Windows。".to_string())
    }
}

pub fn run_host_virtual_mic_playback(
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    stop_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<String, String> {
    #[cfg(windows)]
    {
        windows::audio_mic::run_host_virtual_mic_playback(rx, stop_flag)
    }
    #[cfg(not(windows))]
    {
        let _ = (rx, stop_flag);
        Err("虚拟麦克风驱动回放目前仅支持 Windows。".to_string())
    }
}

#[cfg(windows)]
pub use windows::audio_mic::HostVirtualMicSwitchState;

#[cfg(not(windows))]
pub struct HostVirtualMicSwitchState {
    pub prev_console_id: Option<String>,
    pub prev_comm_id: Option<String>,
    pub switched_to_virtual: bool,
}

pub fn activate_host_virtual_mic_default() -> HostVirtualMicSwitchState {
    #[cfg(windows)]
    {
        windows::audio_mic::activate_host_virtual_mic_default()
    }
    #[cfg(not(windows))]
    {
        HostVirtualMicSwitchState {
            prev_console_id: None,
            prev_comm_id: None,
            switched_to_virtual: false,
        }
    }
}

pub fn restore_host_previous_mic_default(state: &HostVirtualMicSwitchState) {
    #[cfg(windows)]
    {
        windows::audio_mic::restore_host_previous_mic_default(state);
    }
    #[cfg(not(windows))]
    {
        let _ = state;
    }
}

pub fn auto_fix_audio_routing_for_remote() -> Result<String, String> {
    #[cfg(windows)]
    {
        windows::audio_mic::auto_fix_audio_routing_for_remote()
    }
    #[cfg(not(windows))]
    {
        Err("一键音频路由修正目前仅支持 Windows。".to_string())
    }
}

pub async fn download_and_extract_vbcable(driver_dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    std::fs::create_dir_all(driver_dir).map_err(|e| format!("创建驱动缓存目录失败: {e}"))?;
    let setup_exe = driver_dir.join("VBCABLE_Setup_x64.exe");
    if setup_exe.exists() {
        return Ok(setup_exe);
    }

    let zip_path = driver_dir.join(VBCABLE_OFFICIAL_ZIP_FILENAME);
    let mut source_zip: Option<std::path::PathBuf> = None;

    // 1. Prefer bundled / local offline archive (e.g. `<install_dir>\installers\VBCABLE_Driver_Pack46.zip`)
    if let Some(local_cand) =
        crate::engines::installer::detect_existing_local_installer(VBCABLE_OFFICIAL_ZIP_FILENAME)
    {
        let p = std::path::PathBuf::from(local_cand);
        if crate::engines::installer::verify_file_sha256(&p, VBCABLE_OFFICIAL_ZIP_SHA256).is_ok() {
            source_zip = Some(p);
        }
    }

    // 2. Reuse verified cached archive in driver_dir if present
    if source_zip.is_none()
        && zip_path.is_file()
        && crate::engines::installer::verify_file_sha256(&zip_path, VBCABLE_OFFICIAL_ZIP_SHA256)
            .is_ok()
    {
        source_zip = Some(zip_path.clone());
    }

    // 3. Fallback to official download only when bundled archive is unavailable
    let archive_to_extract = match source_zip {
        Some(local_zip) => local_zip,
        None => {
            let client = reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(15))
                .timeout(std::time::Duration::from_secs(45))
                .user_agent("FineDesk/0.2")
                .build()
                .map_err(|e| format!("初始化下载客户端失败: {e}"))?;
            let resp = client
                .get(VBCABLE_OFFICIAL_ZIP_URL)
                .send()
                .await
                .map_err(|e| format!("下载 VB-CABLE 官方驱动失败，请检查网络：{e}"))?;
            if !resp.status().is_success() {
                return Err(format!("下载 VB-CABLE 官方驱动失败：HTTP {}", resp.status()));
            }
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| format!("读取驱动安装包失败: {e}"))?;
            std::fs::write(&zip_path, &bytes).map_err(|e| format!("保存驱动压缩包失败: {e}"))?;
            crate::engines::installer::verify_file_sha256(&zip_path, VBCABLE_OFFICIAL_ZIP_SHA256)?;
            zip_path
        }
    };

    let dir_clone = driver_dir.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let file = std::fs::File::open(&archive_to_extract)
            .map_err(|e| format!("打开 VB-CABLE 压缩包失败: {e}"))?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|e| format!("解压 VB-CABLE 驱动包失败: {e}"))?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
            let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
                continue;
            };
            let target = dir_clone.join(rel);
            if entry.is_dir() {
                let _ = std::fs::create_dir_all(&target);
            } else {
                if let Some(p) = target.parent() {
                    let _ = std::fs::create_dir_all(p);
                }
                let mut out = std::fs::File::create(&target)
                    .map_err(|e| format!("写入驱动文件失败: {e}"))?;
                std::io::copy(&mut entry, &mut out)
                    .map_err(|e| format!("解压驱动文件失败: {e}"))?;
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("解压任务异常: {e}"))??;

    if !setup_exe.exists() {
        return Err("解压完成但未找到 VBCABLE_Setup_x64.exe，请访问 vb-audio.com/Cable 手动安装".into());
    }
    Ok(setup_exe)
}

#[cfg(windows)]
pub type SingleInstanceGuard = windows::overlay_win32::SingleInstanceGuard;

#[cfg(not(windows))]
pub struct SingleInstanceGuard;

pub fn acquire_single_instance_or_focus_existing(
    activate_if_existing: bool,
) -> Option<SingleInstanceGuard> {
    #[cfg(windows)]
    {
        windows::overlay_win32::acquire_single_instance_or_focus_existing(activate_if_existing)
    }
    #[cfg(not(windows))]
    {
        let _ = activate_if_existing;
        Some(SingleInstanceGuard)
    }
}

pub fn spawn_single_instance_wakeup_listener<F>(on_wake: F)
where
    F: Fn() + Send + 'static,
{
    #[cfg(windows)]
    {
        windows::overlay_win32::spawn_single_instance_wakeup_listener(on_wake);
    }
    #[cfg(not(windows))]
    {
        let _ = on_wake;
    }
}

#[cfg(windows)]
pub use windows::autostart::AutoStartStatus;

#[cfg(not(windows))]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AutoStartStatus {
    pub enabled: bool,
    pub matches_current_exe: bool,
    pub starts_minimized: bool,
    #[serde(default)]
    pub blocked_by_task_manager: bool,
    #[serde(default)]
    pub running_from_temp_dir: bool,
    pub registered_command: Option<String>,
    pub current_exe_path: String,
    #[serde(default)]
    pub service_installed: bool,
    #[serde(default)]
    pub service_running: bool,
    #[serde(default)]
    pub service_start_auto: bool,
    #[serde(default)]
    pub service_matches_current_exe: bool,
    #[serde(default)]
    pub service_binary_path: Option<String>,
    #[serde(default)]
    pub autostart_mode: String,
}

pub fn probe_windows_autostart() -> AutoStartStatus {
    #[cfg(windows)]
    {
        windows::autostart::probe_windows_autostart()
    }
    #[cfg(not(windows))]
    {
        AutoStartStatus {
            enabled: false,
            matches_current_exe: false,
            starts_minimized: true,
            blocked_by_task_manager: false,
            running_from_temp_dir: false,
            registered_command: None,
            current_exe_path: String::new(),
            service_installed: false,
            service_running: false,
            service_start_auto: false,
            service_matches_current_exe: false,
            service_binary_path: None,
            autostart_mode: "disabled".to_string(),
        }
    }
}

#[cfg(windows)]
pub use windows::service_manager::{
    FINEDESK_SERVICE_NAME, ServiceInstallAction, WindowsServiceProbe, apply_service_action,
    format_service_image_path, probe_finedesk_service, run_scm_service_dispatcher,
    service_command_matches_exe,
};

#[cfg(not(windows))]
pub const FINEDESK_SERVICE_NAME: &str = "FineDeskService";

#[cfg(not(windows))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceInstallAction {
    InstallAndStart,
    Start,
    Stop,
    Uninstall,
    Repair,
}

#[cfg(not(windows))]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WindowsServiceProbe {
    pub service_name: String,
    pub installed: bool,
    pub running: bool,
    pub current_state: String,
    pub start_type_auto: bool,
    pub binary_path: Option<String>,
    pub matches_current_exe: bool,
}

#[cfg(not(windows))]
pub fn probe_finedesk_service() -> WindowsServiceProbe {
    WindowsServiceProbe {
        service_name: FINEDESK_SERVICE_NAME.to_string(),
        installed: false,
        running: false,
        current_state: "not_installed".to_string(),
        start_type_auto: false,
        binary_path: None,
        matches_current_exe: false,
    }
}

#[cfg(not(windows))]
pub fn apply_service_action(
    _action: ServiceInstallAction,
    _exe_path: &std::path::Path,
) -> Result<WindowsServiceProbe, String> {
    Err("Windows 系统守护服务仅支持 Windows 平台。".to_string())
}

#[cfg(windows)]
pub use windows::wol_probe::{
    WolAdapterSnapshot, WolHostProbeSnapshot, detect_local_physical_macs, probe_windows_wol_host,
};

#[cfg(not(windows))]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WolAdapterSnapshot {
    pub name: String,
    pub description: String,
    pub adapter_guid: String,
    pub mac_address: String,
    pub ipv4: Option<String>,
    pub prefix_len: Option<u8>,
    pub is_up: bool,
    pub is_wireless: bool,
    pub is_virtual: bool,
    pub wake_on_magic_packet: Option<bool>,
    pub shutdown_wake_on_lan: Option<bool>,
    pub wake_armed: bool,
}

#[cfg(not(windows))]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WolHostProbeSnapshot {
    pub adapters: Vec<WolAdapterSnapshot>,
    pub fast_startup_enabled: Option<bool>,
    pub powercfg_wake_armed_devices: Vec<String>,
    pub powercfg_error: Option<String>,
}

#[cfg(not(windows))]
pub fn probe_windows_wol_host() -> WolHostProbeSnapshot {
    WolHostProbeSnapshot {
        adapters: Vec::new(),
        fast_startup_enabled: None,
        powercfg_wake_armed_devices: Vec::new(),
        powercfg_error: Some("非 Windows 系统暂不支持硬件 WoL 探测".to_string()),
    }
}

#[cfg(not(windows))]
pub fn detect_local_physical_macs() -> Vec<String> {
    Vec::new()
}

pub fn set_windows_autostart(
    enabled: bool,
    start_minimized: bool,
) -> Result<AutoStartStatus, String> {
    #[cfg(windows)]
    {
        windows::autostart::set_windows_autostart(enabled, start_minimized)
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, start_minimized);
        Err("开机自启目前仅支持 Windows。".to_string())
    }
}

#[cfg(windows)]
pub use windows::audio_mic::PlaybackSinkCandidate;

#[cfg(not(windows))]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PlaybackSinkCandidate {
    pub device_id: String,
    pub friendly_name: String,
    pub is_default: bool,
    pub category: String,
    pub safe_for_mute_sink: bool,
    pub recommended: bool,
    pub reason: String,
}

pub fn list_playback_sink_candidates() -> Vec<PlaybackSinkCandidate> {
    #[cfg(windows)]
    {
        windows::audio_mic::list_playback_sink_candidates()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub fn pick_best_silent_virtual_sink(
    candidates: &[PlaybackSinkCandidate],
) -> Option<PlaybackSinkCandidate> {
    #[cfg(windows)]
    {
        windows::audio_mic::pick_best_silent_virtual_sink(candidates)
    }
    #[cfg(not(windows))]
    {
        let _ = candidates;
        None
    }
}

pub fn match_configured_sink<'a>(
    configured: &str,
    candidates: &'a [PlaybackSinkCandidate],
) -> Option<&'a PlaybackSinkCandidate> {
    #[cfg(windows)]
    {
        windows::audio_mic::match_configured_sink(configured, candidates)
    }
    #[cfg(not(windows))]
    {
        let _ = (configured, candidates);
        None
    }
}

pub fn focus_window_by_pid(pid: u32) -> bool {
    #[cfg(windows)]
    {
        windows::overlay_win32::focus_window_by_pid(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}
