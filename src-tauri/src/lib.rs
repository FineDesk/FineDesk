mod commands;
mod overlay_manager;
mod state;

use state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            commands::host::run_preflight,
            commands::host::preview_sunshine_conf_diff,
            commands::host::export_portable_bundle,
            commands::client::load_saved_devices,
            commands::client::save_devices,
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
