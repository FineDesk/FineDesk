use serde::Serialize;

use finedesk_core::engines::negotiator::negotiate_stream_config;
use finedesk_core::engines::preflight::run_host_preflight;
use finedesk_core::engines::sunshine::{SunshineConfigOptions, merge_optimal_sunshine_conf};
use finedesk_core::model::{DeviceCard, PortableClientBundle, PreflightReport};

#[derive(Debug, Clone, Serialize)]
pub struct SunshineDiffPreview {
    pub target_path: String,
    pub merged_content: String,
    pub diff_lines: Vec<String>,
}

#[tauri::command]
pub async fn run_preflight() -> Result<PreflightReport, String> {
    Ok(run_host_preflight().await)
}

#[tauri::command]
pub async fn preview_sunshine_conf_diff(
    sync_refresh_rate: bool,
    use_nvenc: bool,
) -> Result<SunshineDiffPreview, String> {
    let status = finedesk_core::platform::probe_sunshine_service().await;
    let target_path = status
        .real_config_path
        .unwrap_or_else(|| r"C:\Program Files\Sunshine\config\sunshine.conf".into());
    let existing = std::fs::read_to_string(&target_path).unwrap_or_default();

    let opts = SunshineConfigOptions {
        sync_refresh_rate,
        use_nvenc,
        revert_delay_ms: 1500,
    };
    let (merged_content, diff_lines) = merge_optimal_sunshine_conf(&existing, &opts);

    Ok(SunshineDiffPreview {
        target_path,
        merged_content,
        diff_lines,
    })
}

#[tauri::command]
pub async fn export_portable_bundle(
    device: DeviceCard,
    tailscale_auth_key: Option<String>,
) -> Result<PortableClientBundle, String> {
    let stream_cfg = negotiate_stream_config(
        &device,
        &[],
        Some((device.preferred_width, device.preferred_height)),
    );
    Ok(PortableClientBundle::new(
        device,
        stream_cfg,
        tailscale_auth_key,
    ))
}
