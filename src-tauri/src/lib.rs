mod commands;
mod overlay_manager;
mod state;
mod stream_manager;

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};

use finedesk_core::engines::chat::{ChatMessage, IncomingChatMessage};
use finedesk_core::engines::file_transfer::IncomingFileReceived;
use finedesk_core::engines::installer::{
    default_moonlight_runtime_dir, extract_moonlight_zip, inspect_moonlight_runtime,
    load_moonlight_component,
};
use finedesk_core::engines::daemon::{
    DEFAULT_HEARTBEAT_INTERVAL_SECS, DaemonConfigSnapshot, DaemonIpcClient, DaemonWolChannelConfig,
};
use finedesk_core::engines::pairing_bridge::{
    PAIRING_BRIDGE_PORT, run_pairing_bridge_listener_with_shutdown,
};
use finedesk_core::engines::wol::{
    MAX_HELPER_POLL_INTERVAL_SECS, MIN_HELPER_POLL_INTERVAL_SECS, WolChannelRole,
    WolReplayCache, decrypt_channel_secret, load_wol_local_config_at, poll_wol_config_once,
};
use finedesk_core::engines::updater::probe_finedesk_service_installed;
use finedesk_core::engines::sunshine_api::{
    SunshineAuthState, auto_initialize_sunshine_credentials, close_active_sunshine_app,
    probe_sunshine_auth_state, probe_sunshine_serverinfo_busy,
};

use state::{AppState, append_chat_message, save_host_pairing_config};

fn wol_role_to_str(role: WolChannelRole) -> &'static str {
    match role {
        WolChannelRole::ControllerOnly => "controller_only",
        WolChannelRole::HelperOnly => "helper_only",
        WolChannelRole::HelperAndController => "helper_and_controller",
    }
}

pub fn build_full_daemon_config_snapshot(state: &AppState) -> DaemonConfigSnapshot {
    let mut cfg = state.pairing_bridge.get_config();
    if cfg.access_password.trim().is_empty() {
        cfg = state::load_or_init_host_pairing_config();
    }
    let relay = state::load_relay_settings();
    let receive_dir = state.pairing_bridge.receive_dir();
    let wol_cfg = load_wol_local_config_at(&commands::wol::wol_config_path());
    state.pairing_bridge.set_wol_channels(wol_cfg.channels.clone());

    let wol_channels = wol_cfg
        .channels
        .iter()
        .filter_map(|c| {
            let secret = decrypt_channel_secret(c).ok()?;
            Some(DaemonWolChannelConfig {
                channel_id: c.channel_id.clone(),
                label: c.label.clone(),
                wol_channel_secret: secret,
                relay_url: c.relay_url.clone(),
                role: wol_role_to_str(c.role).to_string(),
                lan_subnet_cidr: c.lan_subnet_cidr.clone(),
                helper_target_macs: c.helper_target_macs.clone(),
            })
        })
        .collect();

    DaemonConfigSnapshot {
        host_name: state.pairing_bridge.host_name.clone(),
        access_password: cfg.access_password,
        sunshine_username: cfg.sunshine_username,
        sunshine_password: cfg.sunshine_password,
        allow_password_pairing: cfg.allow_password_pairing,
        allow_lan_pairing: cfg.allow_lan_pairing,
        receive_dir: Some(receive_dir.to_string_lossy().into_owned()),
        relay_url: relay.relay_url,
        relay_ttl_secs: relay.ttl_secs,
        wol_helper_enabled: wol_cfg.helper_enabled,
        wol_helper_poll_interval_secs: wol_cfg.helper_poll_interval_secs,
        wol_channels,
    }
}

pub fn spawn_sync_daemon_config(app: &AppHandle) {
    let snapshot = {
        let st = app.state::<AppState>();
        build_full_daemon_config_snapshot(&st)
    };
    tauri::async_runtime::spawn(async move {
        if let Ok(client) = DaemonIpcClient::default_local() {
            let _ = client.sync_config(&snapshot).await;
        }
    });
}

fn start_daemon_heartbeat_if_needed(app: &AppHandle, client: DaemonIpcClient) {
    let st = app.state::<AppState>();
    if st.daemon_ipc_active.swap(true, Ordering::SeqCst) {
        return;
    }
    let tray_pid = std::process::id();
    let hb_app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(
            DEFAULT_HEARTBEAT_INTERVAL_SECS,
        ));
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let st = hb_app.state::<AppState>();
            if st.app_quitting.load(Ordering::SeqCst)
                || !st.daemon_ipc_active.load(Ordering::SeqCst)
            {
                break;
            }
            if client.heartbeat(tray_pid).await.is_err() {
                st.daemon_ipc_active.store(false, Ordering::SeqCst);
                break;
            }
        }
    });
}

pub async fn sync_tray_daemon_bridge_after_service_action(
    app: &AppHandle,
    service_started: bool,
) {
    let st = app.state::<AppState>();
    if !service_started {
        st.daemon_ipc_active.store(false, Ordering::SeqCst);
        return;
    }
    let tray_holds_bridge = st
        .bridge_listen_ip
        .lock()
        .ok()
        .is_some_and(|g| g.is_some());
    if !tray_holds_bridge {
        return;
    }
    if let Ok(client) = DaemonIpcClient::default_local() {
        let snapshot = build_full_daemon_config_snapshot(&st);
        let _ = client.sync_config(&snapshot).await;
        if client.handover(std::process::id()).await.is_ok() {
            start_daemon_heartbeat_if_needed(app, client);
        }
    }
}

/// Start the unified FineDesk local bridge listener on `0.0.0.0:47995` once.
/// If Session 0 `FineDeskService` is running, Tray UI syncs config, executes IPC `handover`
/// so Session 0 stops its `:47995` listener cleanly, binds `:47995` with retry/backoff,
/// and maintains a `5s` IPC heartbeat (with standalone fallback if daemon is absent).
pub fn ensure_tailscale_bridge_started(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let bind_ip_str = "0.0.0.0".to_string();
        let Ok(ip) = bind_ip_str.parse::<IpAddr>() else {
            return;
        };

        let (bridge_state, snapshot, shutdown_rx) = {
            let state = app.state::<AppState>();
            {
                let Ok(mut g) = state.bridge_listen_ip.lock() else {
                    return;
                };
                if g.is_some() {
                    return;
                }
                *g = Some(bind_ip_str.clone());
            }
            let (tx, rx) = tokio::sync::watch::channel(false);
            if let Ok(mut g) = state.bridge_shutdown_tx.lock() {
                *g = Some(tx);
            }
            let snap = build_full_daemon_config_snapshot(&state);
            (state.pairing_bridge.clone(), snap, rx)
        };

        // Negotiate handover with Session 0 daemon if reachable.
        // Retry briefly when FineDeskService is installed to absorb startup races
        // right after boot, login, or silent installation.
        let ipc_attempts = if probe_finedesk_service_installed() { 6 } else { 1 };
        for attempt in 0..ipc_attempts {
            if let Ok(client) = DaemonIpcClient::default_local() {
                if client.status().await.is_ok() {
                    let tray_pid = std::process::id();
                    let _ = client.sync_config(&snapshot).await;
                    if client.handover(tray_pid).await.is_ok() {
                        start_daemon_heartbeat_if_needed(&app, client);
                        break;
                    }
                }
            }
            if attempt + 1 < ipc_attempts {
                tokio::time::sleep(Duration::from_millis(400)).await;
            }
        }

        let h_pair = app.clone();
        let on_incoming_pair = Arc::new(move |req| {
            let _ = h_pair.emit("host://incoming-pair-request", req);
            if let Some(win) = h_pair.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            }
        });

        let h_file = app.clone();
        let on_file_received = Arc::new(move |file_ev: IncomingFileReceived| {
            let st = h_file.state::<AppState>();
            if let Ok(mut list) = st.recent_received_files.lock() {
                list.insert(0, file_ev.clone());
                list.truncate(10);
            }
            let _ = h_file.emit("host://file-received", file_ev.clone());

            // Mirror received file/folder directly into the P2P chat timeline with this sender
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let chat_msg = ChatMessage {
                id: format!("file-in-{now_ms}-{}", file_ev.sha256.chars().take(8).collect::<String>()),
                peer_ip: file_ev.sender_ip.clone(),
                sender_name: file_ev.sender_name.clone(),
                direction: "incoming".into(),
                kind: if file_ev.is_folder { "folder" } else { "file" }.into(),
                text: if file_ev.is_folder {
                    format!("发来文件夹「{}」（共 {} 个文件）", file_ev.file_name, file_ev.item_count)
                } else {
                    format!("发来文件「{}」", file_ev.file_name)
                },
                file_name: Some(file_ev.file_name),
                file_path: Some(file_ev.saved_path),
                size_bytes: Some(file_ev.size_bytes),
                item_count: Some(file_ev.item_count),
                timestamp: file_ev.received_at,
                created_at_ms: now_ms,
            };
            if let Ok(saved) = append_chat_message(chat_msg) {
                let _ = h_file.emit("host://chat-received", saved);
            }
        });

        let h_chat = app.clone();
        let on_chat_received = Arc::new(move |msg: IncomingChatMessage| {
            let chat_msg = ChatMessage {
                id: msg.id,
                peer_ip: msg.sender_ip,
                sender_name: msg.sender_name,
                direction: "incoming".into(),
                kind: "text".into(),
                text: msg.text,
                file_name: None,
                file_path: None,
                size_bytes: None,
                item_count: None,
                timestamp: msg.timestamp,
                created_at_ms: msg.created_at_ms,
            };
            if let Ok(saved) = append_chat_message(chat_msg) {
                let _ = h_chat.emit("host://chat-received", saved);
            }
        });

        let addr = SocketAddr::new(ip, PAIRING_BRIDGE_PORT);
        let backoff_ms = [120u64, 200, 300, 450, 600, 800, 1000, 1200];
        for (idx, delay) in backoff_ms.iter().enumerate() {
            if *shutdown_rx.borrow() {
                break;
            }
            let res = run_pairing_bridge_listener_with_shutdown(
                addr,
                bridge_state.clone(),
                on_incoming_pair.clone(),
                on_file_received.clone(),
                on_chat_received.clone(),
                shutdown_rx.clone(),
            )
            .await;
            if res.is_ok() || *shutdown_rx.borrow() || idx + 1 == backoff_ms.len() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(*delay)).await;
        }

        let st = app.state::<AppState>();
        if let Ok(mut g) = st.bridge_listen_ip.lock() {
            *g = None;
        }
    });
}

fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

fn release_daemon_bridge_sync(app: &AppHandle) {
    let st = app.state::<AppState>();
    if let Ok(mut g) = st.bridge_shutdown_tx.lock() {
        if let Some(tx) = g.take() {
            let _ = tx.send(true);
        }
    }
    if st.daemon_ipc_active.swap(false, Ordering::SeqCst) {
        let tray_pid = std::process::id();
        let handle = std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                rt.block_on(async {
                    if let Ok(client) = DaemonIpcClient::default_local() {
                        let _ = tokio::time::timeout(
                            Duration::from_millis(900),
                            client.release(tray_pid),
                        )
                        .await;
                    }
                });
            }
        });
        let _ = handle.join();
    }
}

pub fn trigger_clean_app_exit(app: &AppHandle) {
    let st = app.state::<AppState>();
    st.app_quitting.store(true, Ordering::SeqCst);
    commands::overlay::stop_remote_mic_passthrough(app);
    if let Ok(mut g) = st.managed_stream.lock() {
        if let Some(mut proc) = g.take() {
            let _ = proc.child.kill();
        }
    }
    let _ = finedesk_core::platform::restore_all_synced_displays();
    release_daemon_bridge_sync(app);
    app.exit(0);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut start_minimized = std::env::args().any(|a| {
        a.eq_ignore_ascii_case("--minimized") || a.eq_ignore_ascii_case("--autostart")
    });
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    {
        let fresh_install = finedesk_core::engines::updater::consume_fresh_install_auto_show(
            &exe_dir,
            &state::resolve_config_data_dir(),
        );
        if start_minimized && fresh_install {
            start_minimized = false;
        }
    }

    let Some(_single_instance_guard) =
        finedesk_core::platform::acquire_single_instance_or_focus_existing(!start_minimized)
    else {
        return;
    };

    tauri::Builder::default()
        .manage(AppState::new())
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    let app_handle = window.app_handle();
                    let st = app_handle.state::<AppState>();
                    let quitting = st.app_quitting.load(Ordering::SeqCst);
                    let min_to_tray = st.minimize_to_tray_on_close.load(Ordering::SeqCst);
                    if !quitting && min_to_tray {
                        api.prevent_close();
                        let _ = window.hide();
                        let _ = app_handle.emit("app://minimized-to-tray", true);
                    } else if !quitting {
                        trigger_clean_app_exit(app_handle);
                    }
                }
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();

            // 0. Native Windows system tray icon + menu so closing main window (or booting with
            //    `--minimized`) keeps `:47995` file-transfer/pairing/mic/clipboard bridge alive.
            if let (Ok(show_item), Ok(sep_item), Ok(quit_item)) = (
                MenuItem::with_id(app, "tray_show", "打开 FineDesk", true, None::<&str>),
                PredefinedMenuItem::separator(app),
                MenuItem::with_id(app, "tray_quit", "退出 FineDesk", true, None::<&str>),
            ) {
                if let Ok(tray_menu) = Menu::with_items(app, &[&show_item, &sep_item, &quit_item]) {
                    let mut tray_builder = TrayIconBuilder::with_id("main-tray")
                        .tooltip("FineDesk · 超清远程桌面")
                        .menu(&tray_menu)
                        .show_menu_on_left_click(false)
                        .on_menu_event(|app_h, ev| match ev.id().as_ref() {
                            "tray_show" => show_main_window(app_h),
                            "tray_quit" => trigger_clean_app_exit(app_h),
                            _ => {}
                        })
                        .on_tray_icon_event(|tray, ev| match ev {
                            TrayIconEvent::Click {
                                button: MouseButton::Left,
                                button_state: MouseButtonState::Up,
                                ..
                            }
                            | TrayIconEvent::DoubleClick {
                                button: MouseButton::Left,
                                ..
                            } => {
                                show_main_window(tray.app_handle());
                            }
                            _ => {}
                        });
                    if let Some(icon) = app.default_window_icon().cloned() {
                        tray_builder = tray_builder.icon(icon);
                    }
                    let _ = tray_builder.build(app);
                }
            }

            let h_wake = handle.clone();
            finedesk_core::platform::spawn_single_instance_wakeup_listener(move || {
                show_main_window(&h_wake);
            });

            if !start_minimized {
                show_main_window(&handle);
            }

            // 0b. Default-enable HKCU silent tray auto-start on boot (zero UAC) unless user
            //     explicitly opted out or launched from an ephemeral archive/TEMP preview folder,
            //     AND automatically heal stale exe paths / Task Manager disable flags after upgrades.
            {
                let prefs = state::load_client_preferences();
                if !prefs.windows_autostart_opt_out {
                    tauri::async_runtime::spawn(async move {
                        let _ = tokio::task::spawn_blocking(|| {
                            let st = finedesk_core::platform::probe_windows_autostart();
                            if !st.running_from_temp_dir
                                && (!st.enabled
                                    || !st.matches_current_exe
                                    || !st.starts_minimized
                                    || st.blocked_by_task_manager)
                            {
                                let _ = finedesk_core::platform::set_windows_autostart(true, true);
                            }
                        })
                        .await;
                    });
                }
            }

            // 0c. Ensure Windows Tailscale runs in `--unattended` (`ForceDaemon=true`) mode and
            //     automatically wake/watch any post-reboot `Stopped`/`Starting`/`NoState` node
            //     across the first ~30s boot window (handles Wi-Fi / Windows Service boot race).
            {
                let h_ts = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let retry_delays_secs = [0u64, 4, 8, 12];
                    let mut saw_offline = false;
                    for delay in retry_delays_secs {
                        if delay > 0 {
                            tokio::time::sleep(Duration::from_secs(delay)).await;
                        }
                        let outcome = tokio::task::spawn_blocking(
                            finedesk_core::engines::tailscale::ensure_tailscale_unattended_and_resume,
                        )
                        .await;
                        let Ok(res) = outcome else {
                            break;
                        };
                        if !res.status.installed || res.needs_login {
                            break;
                        }
                        if res.resumed || (saw_offline && res.status.backend_state == "Running") {
                            let _ = h_ts.emit("network://tailscale-recovered", res);
                            break;
                        }
                        if res.status.backend_state == "Running" {
                            break;
                        }
                        saw_offline = true;
                    }
                });
            }

            // 1. Silent 1-second background Moonlight extraction if official zip exists locally
            let h_extract = handle.clone();
            tauri::async_runtime::spawn(async move {
                let dir = default_moonlight_runtime_dir();
                let st = inspect_moonlight_runtime(&dir);
                if !st.ready {
                    if let Some(zip_str) = st.detected_local_archive {
                        let expected_sha = load_moonlight_component().ok().and_then(|c| c.sha256);
                        let zip_path = std::path::PathBuf::from(zip_str);
                        let dir_clone = dir.clone();
                        let res = tokio::task::spawn_blocking(move || {
                            extract_moonlight_zip(&zip_path, &dir_clone, expected_sha.as_deref())
                        })
                        .await;
                        if matches!(res, Ok(Ok(_))) {
                            let _ = finedesk_core::engines::moonlight::ensure_portable_base_config(&dir);
                            let updated = inspect_moonlight_runtime(&dir);
                            let _ = h_extract.emit("runtime://ready", updated);
                        }
                    }
                } else {
                    let _ = finedesk_core::engines::moonlight::ensure_portable_base_config(&dir);
                }
            });

            // 2. Start Tailscale-scoped pairing bridge listener (`<tailscale_ip>:47995`)
            let h_inv = handle.clone();
            let h_trust = handle.clone();
            {
                let st = handle.state::<AppState>();
                st.pairing_bridge.set_invite_change_listener(move |session| {
                    let app_st = h_inv.state::<AppState>();
                    let view = commands::host::build_temp_invite_view(&app_st, session);
                    let _ = h_inv.emit("host://invite-updated", view);
                });
                st.pairing_bridge.set_mutual_trust_listener(move |ev| {
                    let local_lans = finedesk_core::platform::detect_local_lan_ipv4s();
                    let self_ts = finedesk_core::engines::tailscale::query_local_tailscale()
                        .self_ipv4
                        .unwrap_or_default();

                    let mut saved_ips: Vec<String> = Vec::new();
                    for ip in &ev.peer_ips {
                        let clean = ip.trim();
                        if clean.is_empty()
                            || clean == "127.0.0.1"
                            || clean.eq_ignore_ascii_case("localhost")
                            || clean == "::1"
                            || (!self_ts.is_empty() && clean.eq_ignore_ascii_case(&self_ts))
                            || local_lans.iter().any(|l| l.eq_ignore_ascii_case(clean))
                        {
                            continue;
                        }
                        if state::save_peer_access_password(clean, &ev.peer_access_password).is_ok()
                        {
                            saved_ips.push(clean.to_string());
                        }
                    }

                    if !saved_ips.is_empty() {
                        let _ = h_trust.emit(
                            "client://peer-passwords-updated",
                            state::list_saved_peer_password_hosts(),
                        );

                        // For pure-LAN peers (no Tailscale CGNAT IP in peer_ips), auto-save a device card
                        // if not already present so the host can immediately chat/send files/connect back.
                        let has_ts_ip = saved_ips.iter().any(|ip| {
                            ip.parse::<std::net::Ipv4Addr>()
                                .ok()
                                .is_some_and(finedesk_core::engines::pairing_bridge::is_tailscale_cgnat_v4)
                        });
                        if !has_ts_ip {
                            let existing = commands::client::load_saved_devices_sync();
                            let already_known = existing.iter().any(|d| {
                                saved_ips
                                    .iter()
                                    .any(|ip| d.tailscale_ip.trim().eq_ignore_ascii_case(ip))
                            });
                            if !already_known {
                                if let Some(primary_ip) = saved_ips.first() {
                                    let card = finedesk_core::model::DeviceCard {
                                        id: format!("trusted-{}", primary_ip.replace('.', "-")),
                                        name: ev.peer_name.clone(),
                                        tailscale_ip: primary_ip.clone(),
                                        app_name: "Desktop".into(),
                                        host_max_refresh_hz: ev.peer_max_refresh_hz.clamp(60, 240),
                                        preferred_width: 1920,
                                        preferred_height: 1080,
                                        target_fps: ev.peer_max_refresh_hz.clamp(60, 240),
                                        bitrate_kbps: 35_000,
                                        yuv444: true,
                                        rdp_fallback_enabled: false,
                                        prefer_windowed: false,
                                        mac_address: None,
                                        lan_ip: None,
                                        subnet_mask: None,
                                        wol_broadcast_ip: None,
                                        wol_port: None,
                                        wol_relay_enabled: false,
                                        wol_channel_id: None,
                                    };
                                    if let Ok(all) = commands::client::upsert_saved_device(card) {
                                        let _ = h_trust.emit("client://devices-updated", all);
                                    }
                                }
                            }
                        }

                        #[derive(serde::Serialize, Clone)]
                        struct MutualTrustEvent {
                            peer_name: String,
                            trusted_ips: Vec<String>,
                        }
                        let _ = h_trust.emit(
                            "host://mutual-trust-established",
                            MutualTrustEvent {
                                peer_name: ev.peer_name,
                                trusted_ips: saved_ips,
                            },
                        );
                    }
                });
            }
            ensure_tailscale_bridge_started(handle.clone());

            // 3. Zero-perception background auto-init if local Sunshine is fresh (`302 /welcome`)
            //    + heal any stuck VB-CABLE / virtual audio hijack on startup while idle.
            tauri::async_runtime::spawn(async move {
                let _ = tokio::task::spawn_blocking(|| {
                    let st = finedesk_core::platform::probe_audio_environment();
                    if st.playback_hijacked_by.is_some() || st.default_mic_is_virtual {
                        let _ = finedesk_core::platform::auto_fix_audio_routing_for_remote();
                    }
                })
                .await;
            });
            let h_auto_init = handle.clone();
            tauri::async_runtime::spawn(async move {
                let state = h_auto_init.state::<AppState>();
                if state.pairing_bridge.get_config().sunshine_bound() {
                    return;
                }
                // Freshly installed Sunshine takes ~15-25s on first boot to probe GPU encoders
                // before opening HTTPS :47990; retry up to 60s (30 x 2s) so new installs
                // automatically bind DPAPI credentials and flip to green without manual clicks.
                for attempt in 0..30 {
                    if state.app_quitting.load(Ordering::SeqCst) {
                        break;
                    }
                    match probe_sunshine_auth_state().await {
                        SunshineAuthState::Uninitialized => {
                            if let Ok((u, p)) = auto_initialize_sunshine_credentials().await {
                                let mut cfg = state.pairing_bridge.get_config();
                                cfg.sunshine_username = Some(u);
                                cfg.sunshine_password = Some(p);
                                if save_host_pairing_config(&cfg).is_ok() {
                                    state.pairing_bridge.update_config(cfg);
                                    spawn_sync_daemon_config(&h_auto_init);
                                    if let Ok(view) =
                                        commands::host::get_host_pairing_status(h_auto_init.clone())
                                            .await
                                    {
                                        let _ = h_auto_init.emit("host://pairing-updated", view);
                                    }
                                }
                            }
                            break;
                        }
                        SunshineAuthState::Unreachable if attempt < 29 => {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                        _ => break,
                    }
                }
            });

            // 4. Host-side automatic paused-session cleanup & temp-invite lifecycle watcher:
            //    - Auto-cleans paused Sunshine sessions after 3s idle so Host returns to idle cleanly.
            //    - Tracks temporary assistance invites: promotes paired -> active when UDP stream starts,
            //      auto-revokes & unpairs temporary guest certificate 3s after stream disconnects,
            //      and auto-expires timed-out waiting invites.
            let h_clean = handle.clone();
            tauri::async_runtime::spawn(async move {
                let mut paused_since: Option<Instant> = None;
                let mut last_auto_close: Option<Instant> = None;
                let mut invite_idle_since: Option<Instant> = None;
                let mut display_sync_idle_since: Option<Instant> = None;
                let mut ticker = tokio::time::interval(Duration::from_millis(1500));
                loop {
                    ticker.tick().await;
                    let (creds, active_invite) = {
                        let st = h_clean.state::<AppState>();
                        let cfg = st.pairing_bridge.get_config();
                        let inv = st.pairing_bridge.get_temp_invite();
                        let c = match (cfg.sunshine_username, cfg.sunshine_password) {
                            (Some(u), Some(p)) if !u.trim().is_empty() && !p.is_empty() => {
                                Some((u, p))
                            }
                            _ => None,
                        };
                        (c, inv)
                    };
                    let Some((u, p)) = creds else {
                        paused_since = None;
                        invite_idle_since = None;
                        continue;
                    };

                    let (udp_active, (busy, _)) = tokio::join!(
                        tokio::task::spawn_blocking(
                            finedesk_core::platform::is_sunshine_udp_stream_active
                        ),
                        probe_sunshine_serverinfo_busy(),
                    );
                    let active_streaming = udp_active.unwrap_or(false);

                    // Auto-restore any temporarily resized secondary monitors if stream went idle
                    // (safety net when client disconnects abruptly without calling /v1/session-close).
                    if active_streaming {
                        display_sync_idle_since = None;
                    } else if finedesk_core::platform::has_synced_displays() {
                        let since = *display_sync_idle_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= Duration::from_secs(3) {
                            let _ = tokio::task::spawn_blocking(
                                finedesk_core::platform::restore_all_synced_displays,
                            )
                            .await;
                            display_sync_idle_since = None;
                        }
                    } else {
                        display_sync_idle_since = None;
                    }

                    // Temporary assistance lifecycle tracking
                    if let Some(inv) = active_invite {
                        let st = h_clean.state::<AppState>();
                        if active_streaming {
                            invite_idle_since = None;
                            if inv.status == "paired" {
                                let _ = st.pairing_bridge.promote_temp_invite_active();
                            }
                        } else if inv.status == "active" && inv.auto_revoke_on_disconnect {
                            let since = *invite_idle_since.get_or_insert_with(Instant::now);
                            if since.elapsed() >= Duration::from_secs(3) {
                                let _ = st.pairing_bridge.revoke_temp_invite_async(true).await;
                                if let Ok(mut g) = st.active_temp_invite_meta.lock() {
                                    *g = None;
                                }
                                invite_idle_since = None;
                            }
                        } else {
                            invite_idle_since = None;
                        }
                    } else {
                        invite_idle_since = None;
                    }

                    if active_streaming || !busy {
                        paused_since = None;
                        continue;
                    }

                    let since = *paused_since.get_or_insert_with(Instant::now);
                    let cooldown_ok = last_auto_close
                        .map(|t| t.elapsed() >= Duration::from_secs(6))
                        .unwrap_or(true);
                    if since.elapsed() >= Duration::from_secs(3) && cooldown_ok {
                        last_auto_close = Some(Instant::now());
                        let _ = close_active_sunshine_app(&u, &p).await;
                        paused_since = None;
                    }
                }
            });

            // 5. Startup + 6h periodic zero-telemetry update check emitting `"app://update-state"`
            let h_upd = handle.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let mut ticker = tokio::time::interval(Duration::from_secs(6 * 3600));
                loop {
                    ticker.tick().await;
                    let st = h_upd.state::<AppState>();
                    if st.app_quitting.load(Ordering::SeqCst) {
                        break;
                    }
                    let svc_installed = tokio::task::spawn_blocking(probe_finedesk_service_installed)
                        .await
                        .unwrap_or(false);
                    st.updater.set_service_installed(svc_installed);
                    let emit_app = h_upd.clone();
                    let _ = st
                        .updater
                        .check_for_update(false, move |snap| {
                            let _ = emit_app.emit(
                                commands::updater::UPDATE_STATE_EVENT,
                                snap.clone(),
                            );
                        })
                        .await;
                }
            });

            // 6. Background WoL cross-network relay helper polling loop (active when Session 0
            //    daemon is not already handling polling, and keeps PairingBridgeState synced)
            let h_wol = handle.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let mut replay_cache = WolReplayCache::default();
                loop {
                    let st = h_wol.state::<AppState>();
                    if st.app_quitting.load(Ordering::SeqCst) {
                        break;
                    }
                    let wol_cfg = load_wol_local_config_at(&commands::wol::wol_config_path());
                    st.pairing_bridge.set_wol_channels(wol_cfg.channels.clone());

                    let mut sleep_secs = wol_cfg
                        .helper_poll_interval_secs
                        .clamp(MIN_HELPER_POLL_INTERVAL_SECS, MAX_HELPER_POLL_INTERVAL_SECS);

                    let daemon_running = st.daemon_ipc_active.load(Ordering::SeqCst);
                    if wol_cfg.helper_enabled && !wol_cfg.channels.is_empty() && !daemon_running {
                        let relay = state::load_relay_settings();
                        let (local_macs, local_lan_ips) = tokio::task::spawn_blocking(|| {
                            let macs = finedesk_core::platform::detect_local_physical_macs();
                            let ips: Vec<std::net::Ipv4Addr> =
                                finedesk_core::platform::detect_local_lan_ipv4s()
                                    .into_iter()
                                    .filter_map(|s| s.parse::<std::net::Ipv4Addr>().ok())
                                    .collect();
                            (macs, ips)
                        })
                        .await
                        .unwrap_or_default();

                        let outcome = poll_wol_config_once(
                            &wol_cfg,
                            &relay.relay_url,
                            &local_macs,
                            &local_lan_ips,
                            &mut replay_cache,
                        )
                        .await;
                        for woken in outcome.woken_targets {
                            let _ = h_wol.emit("wol://woke-target", woken);
                        }
                        if let Some(backoff) = outcome.rate_limited_backoff_secs {
                            sleep_secs = sleep_secs.max(backoff);
                        }
                    }

                    tokio::time::sleep(Duration::from_secs(sleep_secs)).await;
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::host::run_preflight,
            commands::host::preview_sunshine_conf_diff,
            commands::host::export_portable_bundle,
            commands::host::get_host_pairing_status,
            commands::host::get_host_setup_overview,
            commands::host::one_click_enable_host,
            commands::host::one_click_restore_host,
            commands::host::export_diagnostics_zip,
            commands::host::reveal_file_in_explorer,
            commands::host::auto_init_sunshine_now,
            commands::host::launch_tailscale_login,
            commands::host::bind_sunshine_credentials,
            commands::host::update_host_access_password,
            commands::host::set_allow_lan_pairing,
            commands::host::get_received_files,
            commands::host::open_received_files_dir,
            commands::host::decide_incoming_pair_request,
            commands::host::allow_pairing_bridge_firewall,
            commands::host::get_host_incoming_session_status,
            commands::host::disconnect_incoming_host_session,
            commands::host::create_temp_invite,
            commands::host::get_temp_invite_status,
            commands::host::revoke_temp_invite,
            commands::host::join_tailscale_with_auth_key,
            commands::host::join_tailscale_from_invite,
            commands::host::install_tailscale_only,
            commands::host::open_external_url,
            commands::host::encode_portable_share_code,
            commands::host::decode_portable_share_code,
            commands::host::get_saved_host_wan_auth_key,
            commands::host::get_engine_tray_status,
            commands::host::apply_silent_engine_mode,
            commands::host::get_relay_settings,
            commands::host::save_relay_settings,
            commands::host::test_relay_connection,
            commands::host::publish_share_short_code,
            commands::host::publish_invite_short_code,
            commands::host::revoke_relay_short_code,
            commands::host::start_auth_key_clipboard_watch,
            commands::host::stop_auth_key_clipboard_watch,
            commands::host::get_local_audio_status,
            commands::host::fix_local_audio_routing,
            commands::host::get_client_preferences,
            commands::host::set_auto_enable_mic_on_connect,
            commands::host::set_minimize_to_tray_on_close,
            commands::host::get_windows_autostart_status,
            commands::host::set_windows_autostart,
            commands::host::resume_tailscale_unattended,
            commands::host::quit_finedesk_app,
            commands::host::get_host_mute_status,
            commands::host::set_host_auto_mute,
            commands::host::open_windows_sound_settings,
            commands::host::install_vbcable_virtual_mic,
            commands::host::check_app_update,
            commands::client::set_window_theme,
            commands::client::import_and_pair_share_code,
            commands::client::claim_relay_short_code,
            commands::client::load_saved_devices,
            commands::client::save_devices,
            commands::client::get_moonlight_runtime_status,
            commands::client::install_moonlight_online,
            commands::client::install_moonlight_from_local_zip,
            commands::client::smart_connect_device,
            commands::client::parse_invite_code,
            commands::client::connect_with_temp_invite,
            commands::client::launch_managed_stream,
            commands::client::stop_active_stream,
            commands::client::pair_host_device,
            commands::client::launch_rdp_fallback,
            commands::client::ping_device_latency,
            commands::client::pick_local_file_to_send,
            commands::client::pick_local_files_to_send,
            commands::client::pick_local_folder_to_send,
            commands::client::inspect_local_paths,
            commands::client::get_saved_peer_password_hosts,
            commands::client::clear_saved_peer_password,
            commands::client::send_file_to_device,
            commands::client::send_chat_text,
            commands::client::get_chat_history,
            commands::client::get_all_chat_histories,
            commands::client::clear_chat_history,
            commands::client::is_stream_active,
            commands::client::negotiate_card_launch,
            commands::client::get_tailscale_status,
            commands::client::open_overlay_preview,
            commands::client::close_overlay_preview,
            commands::file_manager::fm_list_local_dir,
            commands::file_manager::fm_create_local_dir,
            commands::file_manager::fm_list_remote_dir,
            commands::file_manager::fm_create_remote_dir,
            commands::file_manager::fm_upload_to_remote_dir,
            commands::file_manager::fm_download_from_remote_dir,
            commands::overlay::trigger_overlay_hotkey,
            commands::overlay::set_overlay_click_through,
            commands::overlay::set_overlay_pinned,
            commands::overlay::get_overlay_session_state,
            commands::overlay::open_overlay_voice_input,
            commands::overlay::close_overlay_voice_input,
            commands::overlay::trigger_local_voice_typing,
            commands::overlay::send_remote_voice_text,
            commands::overlay::get_remote_mic_state,
            commands::overlay::toggle_remote_mic_passthrough,
            commands::daemon::get_daemon_service_status,
            commands::daemon::set_windows_service_daemon,
            commands::daemon::sync_daemon_service_config,
            commands::updater::get_update_state,
            commands::updater::check_app_update_v2,
            commands::updater::download_and_install_update,
            commands::updater::install_ready_update,
            commands::updater::dismiss_update_push,
            commands::wol::get_wol_config,
            commands::wol::save_wol_config,
            commands::wol::create_wol_channel_invite,
            commands::wol::import_wol_channel_invite,
            commands::wol::run_wol_readiness_wizard,
            commands::wol::disable_windows_fast_startup,
            commands::wol::wake_device_wol,
            commands::wol::test_wol_local_magic_packet,
        ])
        .build(tauri::generate_context!())
        .expect("error while building FineDesk application")
        .run(|app_handle, event| {
            if matches!(
                event,
                tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. }
            ) {
                commands::overlay::stop_remote_mic_passthrough(app_handle);
                release_daemon_bridge_sync(app_handle);
            }
        });
}
