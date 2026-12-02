mod commands;
mod overlay_manager;
mod state;
mod stream_manager;

use state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            commands::host::run_preflight,
            commands::host::preview_sunshine_conf_diff,
            commands::host::export_portable_bundle,
            commands::client::set_window_theme,
            commands::client::load_saved_devices,
            commands::client::save_devices,
            commands::client::get_moonlight_runtime_status,
            commands::client::install_moonlight_online,
            commands::client::install_moonlight_from_local_zip,
            commands::client::launch_managed_stream,
            commands::client::stop_active_stream,
            commands::client::pair_host_device,
            commands::client::launch_rdp_fallback,
            commands::client::ping_device_latency,
            commands::client::is_stream_active,
            commands::client::negotiate_card_launch,
            commands::client::get_tailscale_status,
            commands::client::open_overlay_preview,
            commands::client::close_overlay_preview,
            commands::overlay::trigger_overlay_hotkey,
            commands::overlay::set_overlay_click_through,
            commands::overlay::get_overlay_session_state,
        ])
        .run(tauri::generate_context!())
        .expect("error while running FineDesk application");
}
