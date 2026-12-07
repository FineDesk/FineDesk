use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use finedesk_core::engines::updater::{
    InstallExecutionOutcome, SystemInstallerLauncher, UpdateStateSnapshot,
    probe_finedesk_service_installed,
};

use crate::state::AppState;

pub const UPDATE_STATE_EVENT: &str = "app://update-state";

fn emit_update_state(app: &AppHandle, snapshot: &UpdateStateSnapshot) {
    let _ = app.emit(UPDATE_STATE_EVENT, snapshot.clone());
}

fn schedule_clean_exit(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        crate::trigger_clean_app_exit(&app);
    });
}

#[tauri::command]
pub async fn get_update_state(app: AppHandle) -> Result<UpdateStateSnapshot, String> {
    let state = app.state::<AppState>();
    let service_installed = tokio::task::spawn_blocking(probe_finedesk_service_installed)
        .await
        .unwrap_or(false);
    state.updater.set_service_installed(service_installed);
    Ok(state.updater.snapshot())
}

#[tauri::command]
pub async fn check_app_update_v2(
    app: AppHandle,
    manual: Option<bool>,
) -> Result<UpdateStateSnapshot, String> {
    let state = app.state::<AppState>();
    let service_installed = tokio::task::spawn_blocking(probe_finedesk_service_installed)
        .await
        .unwrap_or(false);
    state.updater.set_service_installed(service_installed);

    let app_for_emit = app.clone();
    let snap = state
        .updater
        .check_for_update(manual.unwrap_or(false), move |s| {
            emit_update_state(&app_for_emit, s);
        })
        .await;
    Ok(snap)
}

#[tauri::command]
pub async fn download_and_install_update(
    app: AppHandle,
) -> Result<InstallExecutionOutcome, String> {
    let state = app.state::<AppState>();
    let service_installed = tokio::task::spawn_blocking(probe_finedesk_service_installed)
        .await
        .unwrap_or(false);
    state.updater.set_service_installed(service_installed);

    let app_dl = app.clone();
    state
        .updater
        .download_update(move |s| {
            emit_update_state(&app_dl, s);
        })
        .await?;

    let app_inst = app.clone();
    let launcher = SystemInstallerLauncher;
    let outcome = state
        .updater
        .install_ready_update(&launcher, move |s| {
            emit_update_state(&app_inst, s);
        })
        .await?;

    if outcome.should_exit_app {
        schedule_clean_exit(app);
    }
    Ok(outcome)
}

#[tauri::command]
pub async fn install_ready_update(app: AppHandle) -> Result<InstallExecutionOutcome, String> {
    let state = app.state::<AppState>();
    let service_installed = tokio::task::spawn_blocking(probe_finedesk_service_installed)
        .await
        .unwrap_or(false);
    state.updater.set_service_installed(service_installed);

    let app_inst = app.clone();
    let launcher = SystemInstallerLauncher;
    let outcome = state
        .updater
        .install_ready_update(&launcher, move |s| {
            emit_update_state(&app_inst, s);
        })
        .await?;

    if outcome.should_exit_app {
        schedule_clean_exit(app);
    }
    Ok(outcome)
}

#[tauri::command]
pub async fn dismiss_update_push(
    app: AppHandle,
    version: Option<String>,
) -> Result<UpdateStateSnapshot, String> {
    let state = app.state::<AppState>();
    let snap = state.updater.dismiss_push(version.as_deref());

    let mut prefs = crate::state::load_client_preferences();
    prefs.dismissed_update_version = snap.dismissed_version.clone();
    crate::state::save_client_preferences(&prefs)?;

    emit_update_state(&app, &snap);
    Ok(snap)
}
