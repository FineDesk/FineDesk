mod commands;
mod overlay_manager;
mod state;
mod stream_manager;

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager};

use finedesk_core::engines::file_transfer::IncomingFileReceived;
use finedesk_core::engines::installer::{
    default_moonlight_runtime_dir, extract_moonlight_zip, inspect_moonlight_runtime,
    load_moonlight_component,
};
use finedesk_core::engines::pairing_bridge::{PAIRING_BRIDGE_PORT, run_pairing_bridge_listener};
use finedesk_core::engines::sunshine_api::{
    SunshineAuthState, auto_initialize_sunshine_credentials, probe_sunshine_auth_state,
};

use state::{AppState, save_host_pairing_config};

/// Start the unified FineDesk local bridge listener on `0.0.0.0:47995` once.
/// Every accepted socket is strictly gated by `is_allowed_peer(peer_ip, cfg.allow_lan_pairing)`
/// BEFORE any HTTP bytes are read: Tailscale (`100.64.0.0/10`) and loopback are always allowed,
/// RFC1918 LAN is allowed only when toggled on, and public internet IPs are ALWAYS rejected.
pub fn ensure_tailscale_bridge_started(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let bind_ip_str = "0.0.0.0".to_string();
        let Ok(ip) = bind_ip_str.parse::<IpAddr>() else {
            return;
        };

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

        let bridge_state = state.pairing_bridge.clone();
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
            let _ = h_file.emit("host://file-received", file_ev);
        });

        let addr = SocketAddr::new(ip, PAIRING_BRIDGE_PORT);
        let _ =
            run_pairing_bridge_listener(addr, bridge_state, on_incoming_pair, on_file_received)
                .await;
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::new())
        .setup(|app| {
            let handle = app.handle().clone();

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
                            let updated = inspect_moonlight_runtime(&dir);
                            let _ = h_extract.emit("runtime://ready", updated);
                        }
                    }
                }
            });

            // 2. Start Tailscale-scoped pairing bridge listener (`<tailscale_ip>:47995`)
            ensure_tailscale_bridge_started(handle.clone());

            // 3. Zero-perception background auto-init if local Sunshine is fresh (`302 /welcome`)
            let h_auto_init = handle.clone();
            tauri::async_runtime::spawn(async move {
                let state = h_auto_init.state::<AppState>();
                if state.pairing_bridge.get_config().sunshine_bound() {
                    return;
                }
                if probe_sunshine_auth_state().await == SunshineAuthState::Uninitialized {
                    if let Ok((u, p)) = auto_initialize_sunshine_credentials().await {
                        let mut cfg = state.pairing_bridge.get_config();
                        cfg.sunshine_username = Some(u);
                        cfg.sunshine_password = Some(p);
                        if save_host_pairing_config(&cfg).is_ok() {
                            state.pairing_bridge.update_config(cfg);
                            if let Ok(view) =
                                commands::host::get_host_pairing_status(h_auto_init.clone()).await
                            {
                                let _ = h_auto_init.emit("host://pairing-updated", view);
                            }
                        }
                    }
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
            commands::client::set_window_theme,
            commands::client::load_saved_devices,
            commands::client::save_devices,
            commands::client::get_moonlight_runtime_status,
            commands::client::install_moonlight_online,
            commands::client::install_moonlight_from_local_zip,
            commands::client::smart_connect_device,
            commands::client::launch_managed_stream,
            commands::client::stop_active_stream,
            commands::client::pair_host_device,
            commands::client::launch_rdp_fallback,
            commands::client::ping_device_latency,
            commands::client::pick_local_file_to_send,
            commands::client::get_saved_peer_password_hosts,
            commands::client::clear_saved_peer_password,
            commands::client::send_file_to_device,
            commands::client::is_stream_active,
            commands::client::negotiate_card_launch,
            commands::client::get_tailscale_status,
            commands::client::open_overlay_preview,
            commands::client::close_overlay_preview,
            commands::overlay::trigger_overlay_hotkey,
            commands::overlay::set_overlay_click_through,
            commands::overlay::set_overlay_pinned,
            commands::overlay::get_overlay_session_state,
        ])
        .run(tauri::generate_context!())
        .expect("error while running FineDesk application");
}
