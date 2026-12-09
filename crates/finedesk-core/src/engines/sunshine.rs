use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::net::TcpStream;

pub const SUNSHINE_REQUIRED_PORTS: [u16; 4] = [47984, 47989, 47990, 48010];

#[derive(Debug, Clone)]
pub struct SunshineConfigOptions {
    pub sync_refresh_rate: bool,
    pub use_nvenc: bool,
    pub revert_delay_ms: u32,
}

impl Default for SunshineConfigOptions {
    fn default() -> Self {
        Self {
            sync_refresh_rate: true,
            use_nvenc: true,
            revert_delay_ms: 1500,
        }
    }
}

/// Resolve real Sunshine config file path from the Windows Service ImagePath.
///
/// Critical invariant from PROJECT_SEED.md #4:
/// `SunshineService` binary sits at `C:\Program Files\Sunshine\tools\sunshinesvc.exe`,
/// whereas the actual working configuration file sits one directory ABOVE `tools`:
/// `C:\Program Files\Sunshine\config\sunshine.conf`.
pub fn resolve_real_config_path(service_image_path: &str) -> PathBuf {
    let trimmed = service_image_path.trim();
    let unquoted = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or(rest)
    } else {
        trimmed.split_whitespace().next().unwrap_or(trimmed)
    };

    let exe_path = Path::new(unquoted);
    let mut base_dir = exe_path
        .parent()
        .unwrap_or_else(|| Path::new(r"C:\Program Files\Sunshine"))
        .to_path_buf();

    if let Some(dir_name) = base_dir.file_name().and_then(|s| s.to_str()) {
        if dir_name.eq_ignore_ascii_case("tools") {
            if let Some(parent) = base_dir.parent() {
                base_dir = parent.to_path_buf();
            }
        }
    }

    base_dir.join("config").join("sunshine.conf")
}

/// Merge verified high-clarity FineDesk settings into an existing `sunshine.conf`
/// without clobbering unrelated user keys.
pub fn merge_optimal_sunshine_conf(
    existing_content: &str,
    opts: &SunshineConfigOptions,
) -> (String, Vec<String>) {
    let mut desired: BTreeMap<&'static str, String> = BTreeMap::new();
    desired.insert("dd_configuration_option", "verify_only".into());
    desired.insert("dd_resolution_option", "auto".into());
    desired.insert(
        "dd_refresh_rate_option",
        if opts.sync_refresh_rate {
            "auto".into()
        } else {
            "disabled".into()
        },
    );
    desired.insert("dd_config_revert_on_disconnect", "enabled".into());
    desired.insert("dd_config_revert_delay", opts.revert_delay_ms.to_string());
    desired.insert("upnp", "disabled".into());
    desired.insert("address_family", "ipv4".into());
    desired.insert("hevc_mode", "0".into());
    desired.insert("stream_audio", "enabled".into());
    desired.insert("system_tray", "disabled".into());

    if opts.use_nvenc {
        desired.insert("encoder", "nvenc".into());
        // P2 + quarter_res two-pass keeps HEVC 4:4:4 text razor-sharp while cutting burst encode
        // latency on sudden screen redraws compared to P4 + full_res.
        desired.insert("nvenc_preset", "2".into());
        desired.insert("nvenc_twopass", "quarter_res".into());
        desired.insert("nvenc_spatial_aq", "enabled".into());
    }

    let mut seen_keys = std::collections::HashSet::new();
    let mut out_lines = Vec::new();
    let mut diff_summary = Vec::new();

    for raw_line in existing_content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            out_lines.push(raw_line.to_string());
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let old_val = v.trim();
            if let Some(new_val) = desired.get(key) {
                seen_keys.insert(key.to_string());
                if old_val != new_val {
                    diff_summary.push(format!("{key}: {old_val} -> {new_val}"));
                }
                out_lines.push(format!("{key} = {new_val}"));
                continue;
            }
        }
        out_lines.push(raw_line.to_string());
    }

    let missing: Vec<_> = desired
        .iter()
        .filter(|(k, _)| !seen_keys.contains(**k))
        .collect();
    if !missing.is_empty() {
        if !out_lines.is_empty() && !out_lines.last().unwrap().is_empty() {
            out_lines.push(String::new());
        }
        out_lines.push("# Managed by FineDesk (HEVC 4:4:4 + 1:1 Auto Display Switch)".into());
        for (k, v) in missing {
            diff_summary.push(format!("+ {k} = {v}"));
            out_lines.push(format!("{k} = {v}"));
        }
    }

    let mut result = out_lines.join("\n");
    if !result.ends_with('\n') {
        result.push('\n');
    }
    (result, diff_summary)
}

/// Read a single key's trimmed non-empty value from `sunshine.conf` (case-insensitive key match).
pub fn read_sunshine_conf_value(conf_content: &str, target_key: &str) -> Option<String> {
    let mut found = None;
    for raw_line in conf_content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim().eq_ignore_ascii_case(target_key) {
                let val = v.trim();
                found = if val.is_empty() {
                    None
                } else {
                    Some(val.to_string())
                };
            }
        }
    }
    found
}

/// Surgically set or remove a single key in `sunshine.conf` without altering unrelated settings or comments.
pub fn set_sunshine_conf_key_only(
    existing_content: &str,
    target_key: &str,
    value: Option<&str>,
) -> (String, bool) {
    let clean_val = value.map(str::trim).filter(|s| !s.is_empty());
    let mut found = false;
    let mut changed = false;
    let mut out_lines: Vec<String> = Vec::new();

    for raw_line in existing_content.lines() {
        let trimmed = raw_line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim().eq_ignore_ascii_case(target_key) {
                    found = true;
                    let old_val = v.trim();
                    match clean_val {
                        Some(new_val) => {
                            if old_val != new_val {
                                changed = true;
                            }
                            out_lines.push(format!("{target_key} = {new_val}"));
                        }
                        None => {
                            changed = true;
                            // Drop line cleanly when clearing key
                        }
                    }
                    continue;
                }
            }
        }
        out_lines.push(raw_line.to_string());
    }

    if !found {
        if let Some(new_val) = clean_val {
            changed = true;
            if !out_lines.is_empty() && !out_lines.last().unwrap().is_empty() {
                out_lines.push(String::new());
            }
            out_lines.push(format!("{target_key} = {new_val}"));
        }
    }

    let mut result = out_lines.join("\n");
    if !result.ends_with('\n') {
        result.push('\n');
    }
    (result, changed)
}

/// Probe which Sunshine local ports are currently accepting TCP connections.
pub async fn probe_sunshine_ports() -> Vec<u16> {
    let mut open = Vec::new();
    for port in SUNSHINE_REQUIRED_PORTS {
        let addr = format!("127.0.0.1:{port}");
        if tokio::time::timeout(Duration::from_millis(250), TcpStream::connect(&addr))
            .await
            .is_ok_and(|res| res.is_ok())
        {
            open.push(port);
        }
    }
    open
}

/// Poll Sunshine service ports up to `max_wait_secs` (typically 25-30s after service restart
/// while Sunshine runs GPU encoder probing).
pub async fn wait_for_sunshine_ready(max_wait_secs: u64) -> Vec<u16> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(max_wait_secs);
    loop {
        let open = probe_sunshine_ports().await;
        if open.len() == SUNSHINE_REQUIRED_PORTS.len() {
            return open;
        }
        if tokio::time::Instant::now() >= deadline {
            return open;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_parent_config_dir_from_tools_sunshinesvc() {
        let raw = r#""C:\Program Files\Sunshine\tools\sunshinesvc.exe" --service"#;
        let resolved = resolve_real_config_path(raw);
        assert_eq!(
            resolved,
            PathBuf::from(r"C:\Program Files\Sunshine\config\sunshine.conf")
        );
    }

    #[test]
    fn merges_optimal_config_preserving_custom_keys() {
        let existing = "sunshine_name = MyOfficePC\nhevc_mode = 3\n";
        let (merged, diff) =
            merge_optimal_sunshine_conf(existing, &SunshineConfigOptions::default());
        assert!(merged.contains("sunshine_name = MyOfficePC"));
        assert!(merged.contains("hevc_mode = 0"));
        assert!(merged.contains("stream_audio = enabled"));
        assert!(merged.contains("system_tray = disabled"));
        assert!(merged.contains("dd_configuration_option = verify_only"));
        assert!(merged.contains("nvenc_preset = 2"));
        assert!(merged.contains("nvenc_twopass = quarter_res"));
        assert!(diff.iter().any(|d| d == "hevc_mode: 3 -> 0"));
    }

    #[test]
    fn reads_sets_and_clears_virtual_sink_key_only() {
        let base = "encoder = nvenc\nsystem_tray = disabled\n";
        assert_eq!(read_sunshine_conf_value(base, "virtual_sink"), None);

        let sink_id = "{0.0.0.00000000}.{cb7cb309-07dc-4cea-89e1-991e4b026524}";
        let (added, changed) = set_sunshine_conf_key_only(base, "virtual_sink", Some(sink_id));
        assert!(changed);
        assert_eq!(
            read_sunshine_conf_value(&added, "virtual_sink").as_deref(),
            Some(sink_id)
        );
        assert!(added.contains("encoder = nvenc"));

        let (_, changed_again) = set_sunshine_conf_key_only(&added, "virtual_sink", Some(sink_id));
        assert!(!changed_again);

        let (cleared, changed_clear) = set_sunshine_conf_key_only(&added, "virtual_sink", None);
        assert!(changed_clear);
        assert_eq!(read_sunshine_conf_value(&cleared, "virtual_sink"), None);
        assert!(cleared.contains("system_tray = disabled"));
    }
}
