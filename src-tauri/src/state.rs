use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use finedesk_core::engines::chat::ChatMessage;
use finedesk_core::engines::file_transfer::IncomingFileReceived;
use finedesk_core::engines::pairing_bridge::{HostPairingConfig, PairingBridgeState};
use finedesk_core::engines::relay::RelaySettings;

fn default_remote_display_count() -> u8 {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveOverlaySession {
    pub host_name: String,
    pub host_ip: String,
    pub connection_kind: String,
    pub latency_ms: Option<u32>,
    pub resolution_label: String,
    pub fps: u32,
    pub bitrate_mbps: u32,
    pub video_codec_label: String,
    pub pixel_aligned: bool,
    pub is_windowed: bool,
    pub is_preview_mode: bool,
    #[serde(default = "default_remote_display_count")]
    pub remote_display_count: u8,
}

impl Default for ActiveOverlaySession {
    fn default() -> Self {
        Self {
            host_name: "预览会话".into(),
            host_ip: "100.64.0.10".into(),
            connection_kind: "direct_p2p".into(),
            latency_ms: Some(11),
            resolution_label: "1920x1080".into(),
            fps: 120,
            bitrate_mbps: 60,
            video_codec_label: "HEVC 4:4:4".into(),
            pixel_aligned: true,
            is_windowed: false,
            is_preview_mode: true,
            remote_display_count: finedesk_core::platform::count_active_displays(),
        }
    }
}

pub struct ManagedStreamProcess {
    pub child: Child,
    pub pid: u32,
    pub host_name: String,
    pub host_ip: String,
    pub ephemeral_close_password: Option<String>,
    pub cleanup_ini_on_exit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempInviteShareMeta {
    pub invite_id: String,
    pub invite_code: String,
    pub share_text: String,
    pub candidate_ips: Vec<String>,
    pub includes_tailscale_auth_key: bool,
}

fn legacy_exe_data_dir() -> PathBuf {
    let base = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("finedesk-data")
}

/// Stable per-user config directory for tiny JSON state files (`< 30 KB` total) so unzipping a
/// newer FineDesk release into a fresh folder NEVER wipes saved devices, DPAPI passwords, host
/// binding, chat history, or preferences. Heavy runtimes/drivers remain next to the executable.
pub fn resolve_config_data_dir() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    if exe_dir.join(".portable").exists() {
        return exe_dir.join("finedesk-data");
    }
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let p = PathBuf::from(appdata);
            if !p.as_os_str().is_empty() {
                return p.join("FineDesk");
            }
        }
    }
    exe_dir.join("finedesk-data")
}

fn migrate_config_file_if_needed(target: &Path, legacy: &Path) {
    if target == legacy || target.exists() || !legacy.exists() {
        return;
    }
    if let Some(parent) = target.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::copy(legacy, target);
}

/// Resolve a tiny JSON config file inside the upgrade-proof config directory, seamlessly migrating
/// any legacy file from `<exe_dir>/finedesk-data/<filename>` on first access without deleting it.
pub fn config_file_path(filename: &str) -> PathBuf {
    let target = resolve_config_data_dir().join(filename);
    let legacy = legacy_exe_data_dir().join(filename);
    migrate_config_file_if_needed(&target, &legacy);
    target
}

pub fn host_pairing_config_path() -> PathBuf {
    config_file_path("host-pairing.json")
}

pub fn load_or_init_host_pairing_config() -> HostPairingConfig {
    let path = host_pairing_config_path();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(mut cfg) = serde_json::from_str::<HostPairingConfig>(&raw) {
            let mut needs_resave = false;
            if let Some(stored_pwd) = cfg.sunshine_password.clone() {
                if !stored_pwd.is_empty() {
                    match finedesk_core::platform::decrypt_local_secret(&stored_pwd) {
                        Ok((plain, was_encrypted)) => {
                            cfg.sunshine_password = Some(plain);
                            if !was_encrypted {
                                // Transparently upgrade legacy M1 plaintext password to Windows DPAPI
                                needs_resave = true;
                            }
                        }
                        Err(_) => {
                            // E.g. copied from another PC/user account -> clear safely so host re-binds
                            cfg.sunshine_username = None;
                            cfg.sunshine_password = None;
                            needs_resave = true;
                        }
                    }
                }
            }
            if needs_resave {
                let _ = save_host_pairing_config(&cfg);
            }
            return cfg;
        }
    }
    let fresh = HostPairingConfig::default();
    let _ = save_host_pairing_config(&fresh);
    fresh
}

pub fn save_host_pairing_config(cfg: &HostPairingConfig) -> Result<(), String> {
    let path = host_pairing_config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建数据目录失败: {e}"))?;
    }
    let mut disk_cfg = cfg.clone();
    if let Some(plain) = disk_cfg.sunshine_password.as_deref() {
        if !plain.is_empty() && !finedesk_core::platform::is_encrypted_local_secret(plain) {
            disk_cfg.sunshine_password =
                Some(finedesk_core::platform::encrypt_local_secret(plain)?);
        }
    }
    let json =
        serde_json::to_string_pretty(&disk_cfg).map_err(|e| format!("序列化配对配置失败: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("保存配对配置失败: {e}"))
}

pub fn is_host_credentials_encrypted_on_disk() -> bool {
    let path = host_pairing_config_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return false;
    };
    let Ok(cfg) = serde_json::from_str::<HostPairingConfig>(&raw) else {
        return false;
    };
    cfg.sunshine_password
        .as_deref()
        .is_some_and(finedesk_core::platform::is_encrypted_local_secret)
}

static PEER_SECRETS_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn peer_secrets_lock() -> &'static Mutex<()> {
    PEER_SECRETS_LOCK.get_or_init(|| Mutex::new(()))
}

pub fn peer_secrets_store_path() -> PathBuf {
    config_file_path("peer-secrets.json")
}

fn normalize_peer_key(host_ip: &str) -> String {
    host_ip.trim().to_ascii_lowercase()
}

fn read_peer_secrets_map(path: &Path) -> BTreeMap<String, String> {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<BTreeMap<String, String>>(&raw).ok())
        .unwrap_or_default()
}

fn write_peer_secrets_map(path: &Path, map: &BTreeMap<String, String>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建数据目录失败: {e}"))?;
    }
    let json =
        serde_json::to_string_pretty(map).map_err(|e| format!("序列化已记住密码失败: {e}"))?;
    fs::write(path, json).map_err(|e| format!("保存已记住密码失败: {e}"))
}

pub fn save_peer_access_password_at(
    path: &Path,
    host_ip: &str,
    plaintext_password: &str,
) -> Result<(), String> {
    let key = normalize_peer_key(host_ip);
    let trimmed = plaintext_password.trim();
    if key.is_empty() || trimmed.is_empty() {
        return Ok(());
    }
    let encrypted = finedesk_core::platform::encrypt_local_secret(trimmed)?;
    let _guard = peer_secrets_lock()
        .lock()
        .map_err(|_| "密码存储锁异常".to_string())?;
    let mut map = read_peer_secrets_map(path);
    map.insert(key, encrypted);
    write_peer_secrets_map(path, &map)
}

pub fn load_peer_access_password_at(path: &Path, host_ip: &str) -> Option<String> {
    let key = normalize_peer_key(host_ip);
    if key.is_empty() {
        return None;
    }
    let _guard = peer_secrets_lock().lock().ok()?;
    let map = read_peer_secrets_map(path);
    let stored = map.get(&key)?;
    finedesk_core::platform::decrypt_local_secret(stored)
        .ok()
        .map(|(plain, _)| plain)
        .filter(|s| !s.trim().is_empty())
}

const HOST_WAN_AUTH_KEY_SLOT: &str = "__host_wan_auth_key__";

pub fn list_saved_peer_password_hosts_at(path: &Path) -> Vec<String> {
    let Ok(_guard) = peer_secrets_lock().lock() else {
        return Vec::new();
    };
    let map = read_peer_secrets_map(path);
    map.into_iter()
        .filter(|(host, _)| host != HOST_WAN_AUTH_KEY_SLOT)
        .filter_map(|(host, stored)| {
            finedesk_core::platform::decrypt_local_secret(&stored)
                .ok()
                .filter(|(plain, _)| !plain.trim().is_empty())
                .map(|_| host)
        })
        .collect()
}

pub fn save_host_wan_auth_key(auth_key: &str) -> Result<(), String> {
    let path = peer_secrets_store_path();
    let trimmed = auth_key.trim();
    if trimmed.is_empty() {
        return clear_peer_access_password_at(&path, HOST_WAN_AUTH_KEY_SLOT);
    }
    save_peer_access_password_at(&path, HOST_WAN_AUTH_KEY_SLOT, trimmed)
}

pub fn load_host_wan_auth_key() -> Option<String> {
    load_peer_access_password_at(&peer_secrets_store_path(), HOST_WAN_AUTH_KEY_SLOT)
}

pub fn clear_peer_access_password_at(path: &Path, host_ip: &str) -> Result<(), String> {
    let key = normalize_peer_key(host_ip);
    if key.is_empty() {
        return Ok(());
    }
    let _guard = peer_secrets_lock()
        .lock()
        .map_err(|_| "密码存储锁异常".to_string())?;
    let mut map = read_peer_secrets_map(path);
    if map.remove(&key).is_some() {
        write_peer_secrets_map(path, &map)?;
    }
    Ok(())
}

pub fn save_peer_access_password(host_ip: &str, plaintext_password: &str) -> Result<(), String> {
    save_peer_access_password_at(&peer_secrets_store_path(), host_ip, plaintext_password)
}

pub fn load_peer_access_password(host_ip: &str) -> Option<String> {
    load_peer_access_password_at(&peer_secrets_store_path(), host_ip)
}

pub fn list_saved_peer_password_hosts() -> Vec<String> {
    list_saved_peer_password_hosts_at(&peer_secrets_store_path())
}

pub fn clear_peer_access_password(host_ip: &str) -> Result<(), String> {
    clear_peer_access_password_at(&peer_secrets_store_path(), host_ip)
}

static CHAT_HISTORY_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
const MAX_CHAT_MESSAGES_PER_PEER: usize = 200;

fn chat_history_lock() -> &'static Mutex<()> {
    CHAT_HISTORY_LOCK.get_or_init(|| Mutex::new(()))
}

pub fn chat_history_store_path() -> PathBuf {
    config_file_path("chat-history.json")
}

fn read_chat_map(path: &Path) -> BTreeMap<String, Vec<ChatMessage>> {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<BTreeMap<String, Vec<ChatMessage>>>(&raw).ok())
        .unwrap_or_default()
}

fn write_chat_map(path: &Path, map: &BTreeMap<String, Vec<ChatMessage>>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建聊天记录目录失败: {e}"))?;
    }
    let json =
        serde_json::to_string_pretty(map).map_err(|e| format!("序列化聊天记录失败: {e}"))?;
    fs::write(path, json).map_err(|e| format!("保存聊天记录失败: {e}"))
}

pub fn append_chat_message(msg: ChatMessage) -> Result<ChatMessage, String> {
    let key = normalize_peer_key(&msg.peer_ip);
    if key.is_empty() {
        return Ok(msg);
    }
    let path = chat_history_store_path();
    let _guard = chat_history_lock()
        .lock()
        .map_err(|_| "聊天存储锁异常".to_string())?;
    let mut map = read_chat_map(&path);
    let list = map.entry(key).or_default();
    if !list.iter().any(|existing| existing.id == msg.id) {
        list.push(msg.clone());
        if list.len() > MAX_CHAT_MESSAGES_PER_PEER {
            let drain_count = list.len() - MAX_CHAT_MESSAGES_PER_PEER;
            list.drain(0..drain_count);
        }
        write_chat_map(&path, &map)?;
    }
    Ok(msg)
}

pub fn load_chat_history(peer_ip: &str) -> Vec<ChatMessage> {
    let key = normalize_peer_key(peer_ip);
    if key.is_empty() {
        return Vec::new();
    }
    let Ok(_guard) = chat_history_lock().lock() else {
        return Vec::new();
    };
    read_chat_map(&chat_history_store_path())
        .remove(&key)
        .unwrap_or_default()
}

pub fn load_all_chat_histories() -> BTreeMap<String, Vec<ChatMessage>> {
    let Ok(_guard) = chat_history_lock().lock() else {
        return BTreeMap::new();
    };
    read_chat_map(&chat_history_store_path())
}

pub fn clear_chat_history_for_peer(peer_ip: &str) -> Result<(), String> {
    let key = normalize_peer_key(peer_ip);
    if key.is_empty() {
        return Ok(());
    }
    let path = chat_history_store_path();
    let _guard = chat_history_lock()
        .lock()
        .map_err(|_| "聊天存储锁异常".to_string())?;
    let mut map = read_chat_map(&path);
    if map.remove(&key).is_some() {
        write_chat_map(&path, &map)?;
    }
    Ok(())
}

pub fn relay_settings_path() -> PathBuf {
    config_file_path("relay-config.json")
}

pub fn load_relay_settings_at(path: &Path) -> RelaySettings {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<RelaySettings>(&raw).ok())
        .unwrap_or_default()
}

pub fn save_relay_settings_at(path: &Path, settings: &RelaySettings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建盲信箱配置目录失败: {e}"))?;
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("序列化盲信箱配置失败: {e}"))?;
    fs::write(path, json).map_err(|e| format!("保存盲信箱配置失败: {e}"))
}

pub fn load_relay_settings() -> RelaySettings {
    load_relay_settings_at(&relay_settings_path())
}

pub fn save_relay_settings(settings: &RelaySettings) -> Result<(), String> {
    save_relay_settings_at(&relay_settings_path(), settings)
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientPreferences {
    #[serde(default = "default_true")]
    pub auto_enable_mic_on_connect: bool,
    #[serde(default = "default_true")]
    pub minimize_to_tray_on_close: bool,
    /// Tracks whether the user explicitly disabled Windows auto-start. Default `false` so fresh
    /// installs automatically enable zero-UAC silent tray auto-start on boot and self-heal moved paths.
    #[serde(default)]
    pub windows_autostart_opt_out: bool,
    #[serde(default)]
    pub dismissed_update_version: Option<String>,
}

impl Default for ClientPreferences {
    fn default() -> Self {
        Self {
            auto_enable_mic_on_connect: true,
            minimize_to_tray_on_close: true,
            windows_autostart_opt_out: false,
            dismissed_update_version: None,
        }
    }
}

pub fn client_preferences_path() -> PathBuf {
    config_file_path("client-prefs.json")
}

pub fn load_client_preferences_at(path: &Path) -> ClientPreferences {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<ClientPreferences>(&raw).ok())
        .unwrap_or_default()
}

pub fn save_client_preferences_at(path: &Path, prefs: &ClientPreferences) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建客户端偏好目录失败: {e}"))?;
    }
    let json = serde_json::to_string_pretty(prefs)
        .map_err(|e| format!("序列化客户端偏好失败: {e}"))?;
    fs::write(path, json).map_err(|e| format!("保存客户端偏好失败: {e}"))
}

pub fn load_client_preferences() -> ClientPreferences {
    load_client_preferences_at(&client_preferences_path())
}

pub fn save_client_preferences(prefs: &ClientPreferences) -> Result<(), String> {
    save_client_preferences_at(&client_preferences_path(), prefs)
}

pub struct AppState {
    pub active_session: Mutex<Option<ActiveOverlaySession>>,
    pub managed_stream: Mutex<Option<ManagedStreamProcess>>,
    pub pairing_bridge: Arc<PairingBridgeState>,
    pub bridge_listen_ip: Mutex<Option<String>>,
    pub recent_received_files: Mutex<Vec<IncomingFileReceived>>,
    pub active_temp_invite_meta: Mutex<Option<TempInviteShareMeta>>,
    pub clipboard_watch_stop: Mutex<Option<Arc<AtomicBool>>>,
    pub minimize_to_tray_on_close: AtomicBool,
    pub app_quitting: AtomicBool,
    pub updater: Arc<finedesk_core::engines::updater::UpdaterManager>,
    pub bridge_shutdown_tx: Mutex<Option<tokio::sync::watch::Sender<bool>>>,
    pub daemon_ipc_active: AtomicBool,
}

impl AppState {
    pub fn new() -> Self {
        let host_name = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "FineDesk-Host".to_string());
        let cfg = load_or_init_host_pairing_config();
        let prefs = load_client_preferences();
        let updater = Arc::new(finedesk_core::engines::updater::UpdaterManager::with_defaults(
            prefs.dismissed_update_version.clone(),
        ));
        Self {
            active_session: Mutex::new(None),
            managed_stream: Mutex::new(None),
            pairing_bridge: Arc::new(PairingBridgeState::new(host_name, cfg)),
            bridge_listen_ip: Mutex::new(None),
            recent_received_files: Mutex::new(Vec::new()),
            active_temp_invite_meta: Mutex::new(None),
            clipboard_watch_stop: Mutex::new(None),
            minimize_to_tray_on_close: AtomicBool::new(prefs.minimize_to_tray_on_close),
            app_quitting: AtomicBool::new(false),
            updater,
            bridge_shutdown_tx: Mutex::new(None),
            daemon_ipc_active: AtomicBool::new(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_secrets_encrypt_on_disk_and_roundtrip_via_dpapi() {
        let tmp = std::env::temp_dir().join(format!(
            "finedesk_peer_secrets_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&tmp);

        save_peer_access_password_at(&tmp, "192.168.10.50", "991580").unwrap();
        save_peer_access_password_at(&tmp, "100.64.0.10", "654321").unwrap();

        let disk_raw = fs::read_to_string(&tmp).unwrap();
        assert!(
            !disk_raw.contains("991580"),
            "Plaintext peer password must NEVER be written to disk"
        );
        assert!(!disk_raw.contains("654321"));
        #[cfg(windows)]
        assert!(disk_raw.contains("dpapi:v1:"));

        assert_eq!(
            load_peer_access_password_at(&tmp, " 192.168.10.50 "),
            Some("991580".to_string())
        );
        assert_eq!(
            list_saved_peer_password_hosts_at(&tmp),
            vec!["100.64.0.10".to_string(), "192.168.10.50".to_string()]
        );

        clear_peer_access_password_at(&tmp, "192.168.10.50").unwrap();
        assert_eq!(load_peer_access_password_at(&tmp, "192.168.10.50"), None);
        assert_eq!(
            list_saved_peer_password_hosts_at(&tmp),
            vec!["100.64.0.10".to_string()]
        );

        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn relay_settings_persist_and_reload() {
        let tmp = std::env::temp_dir().join(format!(
            "finedesk_relay_cfg_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&tmp);

        let initial = load_relay_settings_at(&tmp);
        assert_eq!(initial.ttl_secs, 300);

        let custom = RelaySettings {
            relay_url: "https://relay.example.com".to_string(),
            ttl_secs: 180,
        };
        save_relay_settings_at(&tmp, &custom).unwrap();
        let reloaded = load_relay_settings_at(&tmp);
        assert_eq!(reloaded.relay_url, "https://relay.example.com");
        assert_eq!(reloaded.ttl_secs, 180);

        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn client_preferences_default_auto_mic_on_and_persist() {
        let tmp = std::env::temp_dir().join(format!(
            "finedesk_client_prefs_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&tmp);

        let initial = load_client_preferences_at(&tmp);
        assert!(initial.auto_enable_mic_on_connect);
        assert!(initial.minimize_to_tray_on_close);
        assert!(!initial.windows_autostart_opt_out);

        let disabled = ClientPreferences {
            auto_enable_mic_on_connect: false,
            minimize_to_tray_on_close: false,
            windows_autostart_opt_out: true,
            dismissed_update_version: Some("0.2.0".to_string()),
        };
        save_client_preferences_at(&tmp, &disabled).unwrap();
        let reloaded = load_client_preferences_at(&tmp);
        assert!(!reloaded.auto_enable_mic_on_connect);
        assert!(!reloaded.minimize_to_tray_on_close);
        assert!(reloaded.windows_autostart_opt_out);

        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn migrates_legacy_config_file_without_overwriting_existing() {
        let base = std::env::temp_dir().join(format!("finedesk_mig_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let legacy = base.join("legacy").join("devices.json");
        let target = base.join("appdata").join("devices.json");
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        fs::write(&legacy, r#"[{"id":"old"}]"#).unwrap();

        migrate_config_file_if_needed(&target, &legacy);
        assert_eq!(fs::read_to_string(&target).unwrap(), r#"[{"id":"old"}]"#);

        // Must NOT overwrite target if target already exists
        fs::write(&target, r#"[{"id":"new"}]"#).unwrap();
        migrate_config_file_if_needed(&target, &legacy);
        assert_eq!(fs::read_to_string(&target).unwrap(), r#"[{"id":"new"}]"#);

        let _ = fs::remove_dir_all(&base);
    }
}
