use std::fs;
use std::path::{Path, PathBuf};

use crate::model::StreamLaunchConfig;

#[derive(Debug, Clone)]
pub struct MoonlightLaunchSpec {
    pub executable: PathBuf,
    pub working_dir: PathBuf,
    pub args: Vec<String>,
}

/// Verified Moonlight v6.2.0 Portable INI relative path when `portable.dat` exists.
pub fn portable_ini_path(moonlight_dir: &Path) -> PathBuf {
    moonlight_dir
        .join("Moonlight Game Streaming Project")
        .join("Moonlight.ini")
}

/// Render verified `[General]` settings block for Moonlight Portable v6.2.0.
/// Disables mDNS (`mdns=false`) and network-blocking probes (`detectnetblocking=false`)
/// because FineDesk always connects by explicit IP and does not need Moonlight to bind
/// multicast UDP 5353 (which triggers Windows Firewall popups on first run).
pub fn render_moonlight_ini(cfg: &StreamLaunchConfig) -> String {
    let lines = [
        "[General]".to_string(),
        format!("width={}", cfg.width),
        format!("height={}", cfg.height),
        format!("fps={}", cfg.fps),
        format!("bitrate={}", cfg.bitrate_kbps),
        "unlockbitrate=true".to_string(),
        "autoadjustbitrate=false".to_string(),
        "mdns=false".to_string(),
        "detectnetblocking=false".to_string(),
        format!("videocfg={}", cfg.video_codec.moonlight_ini_code()),
        format!("yuv444={}", cfg.yuv444),
        format!("videodec={}", if cfg.force_hardware_decode { 1 } else { 0 }),
        format!("windowmode={}", cfg.window_mode.moonlight_ini_code()),
        "hdr=false".to_string(),
        format!("vsync={}", cfg.vsync),
        format!("framepacing={}", cfg.frame_pacing),
        format!("gameopts={}", cfg.game_opts),
        format!("mouseacceleration={}", cfg.absolute_mouse),
        format!(
            "capturesyskeys={}",
            if cfg.capture_sys_keys_fullscreen { 1 } else { 0 }
        ),
        "language=3".to_string(),
        "defaultver=2".to_string(),
    ];
    format!("{}\n", lines.join("\n"))
}

/// Ensure `portable.dat` and minimal headless-safe `[General]` keys (`mdns=false`,
/// `detectnetblocking=false`) exist BEFORE the very first `Moonlight.exe pair` runs,
/// preserving any existing client identity (`certificate=`, `key=`, `uniqueid=`) and `[hosts]`.
pub fn ensure_portable_base_config(moonlight_dir: &Path) -> std::io::Result<PathBuf> {
    fs::create_dir_all(moonlight_dir)?;
    let portable_marker = moonlight_dir.join("portable.dat");
    if !portable_marker.exists() {
        fs::write(&portable_marker, b"")?;
    }

    let ini_path = portable_ini_path(moonlight_dir);
    if let Some(parent) = ini_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let existing = fs::read_to_string(&ini_path).unwrap_or_default();
    let minimal_general = "[General]\nmdns=false\ndetectnetblocking=false\nlanguage=3\ndefaultver=2\n";
    let merged = merge_general_section(&existing, minimal_general);
    fs::write(&ini_path, merged)?;
    Ok(ini_path)
}

/// Ensure `portable.dat` and `Moonlight.ini` exist in the Moonlight Portable directory.
pub fn ensure_portable_config(
    moonlight_dir: &Path,
    cfg: &StreamLaunchConfig,
) -> std::io::Result<PathBuf> {
    fs::create_dir_all(moonlight_dir)?;
    let portable_marker = moonlight_dir.join("portable.dat");
    if !portable_marker.exists() {
        fs::write(&portable_marker, b"")?;
    }

    let ini_path = portable_ini_path(moonlight_dir);
    if let Some(parent) = ini_path.parent() {
        fs::create_dir_all(parent)?;
    }

    // Preserve non-[General] sections (such as paired host certificates under [hosts\...])
    let existing = fs::read_to_string(&ini_path).unwrap_or_default();
    let merged = merge_general_section(&existing, &render_moonlight_ini(cfg));
    fs::write(&ini_path, merged)?;
    Ok(ini_path)
}

/// Merge managed FineDesk video/alignment keys into `[General]` while STRICTLY preserving
/// Moonlight's own identity keys (`certificate=`, `key=`, `uniqueid=`, etc.) inside `[General]`
/// as well as all other sections (`[hosts]`, `[gcmapping]`, etc.).
fn merge_general_section(existing: &str, fresh_general: &str) -> String {
    if existing.trim().is_empty() {
        return fresh_general.to_string();
    }

    // Parse managed key-values from `fresh_general` (skipping `[General]` header)
    let mut managed_entries: Vec<(String, String)> = Vec::new();
    for line in fresh_general.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            managed_entries.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let managed_keys: std::collections::HashSet<String> = managed_entries
        .iter()
        .map(|(k, _)| k.to_ascii_lowercase())
        .collect();

    let mut preserved_general_lines: Vec<String> = Vec::new();
    let mut preserved_other_sections: Vec<String> = Vec::new();
    let mut in_general = false;
    let mut seen_any_section = false;

    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            seen_any_section = true;
            in_general = trimmed.eq_ignore_ascii_case("[General]");
            if !in_general {
                preserved_other_sections.push(line.to_string());
            }
            continue;
        }
        if in_general || !seen_any_section {
            if trimmed.is_empty() {
                continue;
            }
            let key_lower = trimmed
                .split_once('=')
                .map(|(k, _)| k.trim().to_ascii_lowercase())
                .unwrap_or_default();
            // Keep certificate=, key=, uniqueid=, and any other non-managed Moonlight settings intact!
            if !managed_keys.contains(&key_lower) {
                preserved_general_lines.push(line.to_string());
            }
        } else {
            preserved_other_sections.push(line.to_string());
        }
    }

    let mut out = String::from("[General]\n");
    for line in preserved_general_lines {
        out.push_str(&line);
        out.push('\n');
    }
    for (k, v) in managed_entries {
        out.push_str(&format!("{k}={v}\n"));
    }

    if !preserved_other_sections.is_empty() {
        out.push('\n');
        out.push_str(preserved_other_sections.join("\n").trim_start());
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

/// Build direct `Moonlight.exe stream` launch spec with `WorkingDirectory` bound to
/// `moonlight_dir` so Qt discovers `portable.dat`.
pub fn build_stream_launch_spec(
    moonlight_dir: &Path,
    cfg: &StreamLaunchConfig,
) -> MoonlightLaunchSpec {
    let mut args = vec![
        "stream".to_string(),
        "--resolution".to_string(),
        format!("{}x{}", cfg.width, cfg.height),
        "--fps".to_string(),
        cfg.fps.to_string(),
        "--bitrate".to_string(),
        cfg.bitrate_kbps.to_string(),
    ];

    if let Some(ps) = cfg.packet_size.filter(|&v| (512..=1392).contains(&v)) {
        args.push("--packet-size".to_string());
        args.push(ps.to_string());
    }

    args.extend([
        "--display-mode".to_string(),
        cfg.window_mode.moonlight_cli_arg().to_string(),
        "--audio-config".to_string(),
        "stereo".to_string(),
        "--no-audio-on-host".to_string(),
        "--no-mute-on-focus-loss".to_string(),
        "--video-codec".to_string(),
        cfg.video_codec.moonlight_cli_arg().to_string(),
        "--video-decoder".to_string(),
        if cfg.force_hardware_decode {
            "hardware".to_string()
        } else {
            "auto".to_string()
        },
        "--capture-system-keys".to_string(),
        if cfg.capture_sys_keys_fullscreen {
            "fullscreen".to_string()
        } else {
            "never".to_string()
        },
    ]);

    args.push(if cfg.yuv444 { "--yuv444" } else { "--no-yuv444" }.into());
    args.push(if cfg.game_opts { "--game-optimization" } else { "--no-game-optimization" }.into());
    args.push(if cfg.absolute_mouse { "--absolute-mouse" } else { "--no-absolute-mouse" }.into());
    args.push(if cfg.vsync { "--vsync" } else { "--no-vsync" }.into());
    args.push(if cfg.frame_pacing { "--frame-pacing" } else { "--no-frame-pacing" }.into());

    args.push(cfg.host.clone());
    args.push(cfg.app.clone());

    MoonlightLaunchSpec {
        executable: moonlight_dir.join("Moonlight.exe"),
        working_dir: moonlight_dir.to_path_buf(),
        args,
    }
}

/// Build `Moonlight.exe pair <host> [--pin <4-digit>]` spec bound to portable WorkingDirectory.
pub fn build_pair_launch_spec(
    moonlight_dir: &Path,
    host: &str,
    pin: Option<&str>,
) -> MoonlightLaunchSpec {
    let mut args = vec!["pair".to_string(), host.trim().to_string()];
    if let Some(p) = pin.map(str::trim).filter(|s| s.len() == 4 && s.chars().all(|c| c.is_ascii_digit())) {
        args.push("--pin".to_string());
        args.push(p.to_string());
    }
    MoonlightLaunchSpec {
        executable: moonlight_dir.join("Moonlight.exe"),
        working_dir: moonlight_dir.to_path_buf(),
        args,
    }
}

/// Build `Moonlight.exe quit <host>` spec to gracefully terminate a remote app session.
pub fn build_quit_launch_spec(moonlight_dir: &Path, host: &str) -> MoonlightLaunchSpec {
    MoonlightLaunchSpec {
        executable: moonlight_dir.join("Moonlight.exe"),
        working_dir: moonlight_dir.to_path_buf(),
        args: vec!["quit".to_string(), host.trim().to_string()],
    }
}

/// Build headless `Moonlight.exe list <host>` spec to verify live mTLS pairing status
/// directly against remote Sunshine (returns exit code 0 only when genuinely paired).
pub fn build_list_launch_spec(moonlight_dir: &Path, host: &str) -> MoonlightLaunchSpec {
    MoonlightLaunchSpec {
        executable: moonlight_dir.join("Moonlight.exe"),
        working_dir: moonlight_dir.to_path_buf(),
        args: vec!["list".to_string(), host.trim().to_string()],
    }
}

/// Check whether `Moonlight.ini` already contains BOTH local client identity (`certificate=` & `key=`)
/// AND a paired host entry matching `host` with a saved `srvcert=` (verified on Moonlight v6.2.0).
pub fn is_host_paired_in_ini(moonlight_dir: &Path, host: &str) -> bool {
    let ini = portable_ini_path(moonlight_dir);
    let Ok(content) = fs::read_to_string(ini) else {
        return false;
    };
    let needle = host.trim();
    if needle.is_empty() {
        return false;
    }
    let has_client_identity =
        content.contains("certificate=") && content.contains("key=");
    if !has_client_identity {
        return false;
    }

    // Parse `[hosts]` indices (`1\manualaddress=192.168.10.50`, `1\localaddress=...`, `1\srvcert=...`)
    let mut matched_indices: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut cert_indices: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut in_hosts = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_hosts = trimmed.eq_ignore_ascii_case("[hosts]");
            continue;
        }
        if !in_hosts {
            continue;
        }
        if let Some((lhs, rhs)) = trimmed.split_once('=') {
            if let Some((idx, field)) = lhs.split_once('\\') {
                let field_l = field.trim().to_ascii_lowercase();
                let val = rhs.trim();
                if matches!(
                    field_l.as_str(),
                    "manualaddress" | "localaddress" | "remoteaddress" | "ipv6address" | "hostname"
                ) && val.eq_ignore_ascii_case(needle)
                {
                    matched_indices.insert(idx.trim().to_string());
                }
                if matches!(field_l.as_str(), "srvcert" | "servercert")
                    && val.contains("BEGIN CERTIFICATE")
                {
                    cert_indices.insert(idx.trim().to_string());
                }
            }
        }
    }

    matched_indices.iter().any(|idx| cert_indices.contains(idx))
}

/// Remove a specific paired host entry matching `host` from `[hosts]` in `Moonlight.ini`,
/// cleanly re-indexing remaining hosts and updating `size=<N>` while strictly preserving
/// `[General]` client certificates/keys and all other paired hosts.
/// Used after a temporary assistance session ends so zero residual pairing stays on disk.
pub fn remove_host_from_moonlight_ini(moonlight_dir: &Path, host: &str) -> Result<bool, String> {
    remove_host_or_uuid_from_moonlight_ini(moonlight_dir, host, None)
}

/// Remove any `[hosts]` entry matching either `host` (IP) OR `remote_uuid` (Sunshine `uniqueid`).
/// Prevents stale dual-IP collisions when the same physical host was previously cached under a
/// LAN IP (`192.168.x.x`) and is now being repaired under a Tailscale IP (`100.x.x.x`).
pub fn remove_host_or_uuid_from_moonlight_ini(
    moonlight_dir: &Path,
    host: &str,
    remote_uuid: Option<&str>,
) -> Result<bool, String> {
    let needle = host.trim();
    let uuid_needle = remote_uuid.map(str::trim).filter(|s| !s.is_empty());
    if needle.is_empty() && uuid_needle.is_none() {
        return Ok(false);
    }
    let ini = portable_ini_path(moonlight_dir);
    let Ok(existing) = fs::read_to_string(&ini) else {
        return Ok(false);
    };
    let (updated, removed) = strip_host_from_ini_content(&existing, needle, uuid_needle);
    if removed {
        fs::write(&ini, updated).map_err(|e| format!("清理主机配对缓存失败: {e}"))?;
    }
    Ok(removed)
}

fn strip_host_from_ini_content(
    content: &str,
    needle: &str,
    uuid_needle: Option<&str>,
) -> (String, bool) {
    let mut before_hosts: Vec<String> = Vec::new();
    let mut hosts_lines: Vec<String> = Vec::new();
    let mut after_hosts: Vec<String> = Vec::new();

    #[derive(PartialEq, Eq)]
    enum Phase {
        Before,
        InHosts,
        After,
    }
    let mut phase = Phase::Before;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if trimmed.eq_ignore_ascii_case("[hosts]") {
                phase = Phase::InHosts;
                continue;
            } else if phase == Phase::InHosts {
                phase = Phase::After;
            }
        }
        match phase {
            Phase::Before => before_hosts.push(line.to_string()),
            Phase::InHosts => hosts_lines.push(line.to_string()),
            Phase::After => after_hosts.push(line.to_string()),
        }
    }

    if hosts_lines.is_empty() {
        return (content.to_string(), false);
    }

    // Group `1\...`, `2\...` lines by numeric index while tracking order of appearance.
    let mut order: Vec<String> = Vec::new();
    let mut grouped: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    let mut matched_indices: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut other_host_lines: Vec<String> = Vec::new();

    for line in &hosts_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.to_ascii_lowercase().starts_with("size=") {
            continue;
        }
        if let Some((lhs, rhs)) = trimmed.split_once('=') {
            if let Some((idx, rest)) = lhs.split_once('\\') {
                let idx_s = idx.trim().to_string();
                if idx_s.chars().all(|c| c.is_ascii_digit()) && !idx_s.is_empty() {
                    if !grouped.contains_key(&idx_s) {
                        order.push(idx_s.clone());
                    }
                    let rest_field = rest.trim().to_ascii_lowercase();
                    let ip_matches = !needle.is_empty()
                        && matches!(
                            rest_field.as_str(),
                            "manualaddress" | "localaddress" | "remoteaddress" | "ipv6address"
                        )
                        && rhs.trim().eq_ignore_ascii_case(needle);
                    let uuid_matches = uuid_needle.is_some_and(|u| {
                        rest_field == "uuid" && rhs.trim().eq_ignore_ascii_case(u)
                    });
                    if ip_matches || uuid_matches {
                        matched_indices.insert(idx_s.clone());
                    }
                    grouped
                        .entry(idx_s)
                        .or_default()
                        .push(format!("{}={}", rest, rhs));
                    continue;
                }
            }
        }
        other_host_lines.push(line.clone());
    }

    if matched_indices.is_empty() {
        return (content.to_string(), false);
    }

    let remaining_groups: Vec<Vec<String>> = order
        .into_iter()
        .filter(|idx| !matched_indices.contains(idx))
        .filter_map(|idx| grouped.remove(&idx))
        .collect();

    let mut out_lines: Vec<String> = Vec::new();
    out_lines.extend(before_hosts);
    out_lines.push("[hosts]".to_string());
    out_lines.push(format!("size={}", remaining_groups.len()));
    for (new_idx, entries) in remaining_groups.iter().enumerate() {
        let num = new_idx + 1;
        for entry in entries {
            out_lines.push(format!("{num}\\{entry}"));
        }
    }
    out_lines.extend(other_host_lines);
    if !after_hosts.is_empty() {
        out_lines.push(String::new());
        out_lines.extend(after_hosts);
    }
    let mut joined = out_lines.join("\n");
    if !joined.ends_with('\n') {
        joined.push('\n');
    }
    (joined, true)
}

/// Launch built-in Windows Remote Desktop (`mstsc.exe`) as emergency fallback over Tailscale IP.
pub fn launch_emergency_rdp(host: &str) -> Result<(), String> {
    let clean = host.trim();
    if clean.is_empty()
        || !clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':')
    {
        return Err("无效的主机地址，已拒绝启动应急远程桌面。".to_string());
    }

    #[cfg(windows)]
    {
        std::process::Command::new("mstsc.exe")
            .arg(format!("/v:{clean}"))
            .spawn()
            .map_err(|e| format!("启动系统远程桌面 (mstsc.exe) 失败: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err("应急 RDP 启动目前仅支持 Windows 客户端。".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{VideoCodec, WindowMode};

    #[test]
    fn preserves_paired_hosts_when_updating_general_section() {
        let existing = "\
[General]
certificate=@ByteArray(-----BEGIN CERTIFICATE-----CLIENT_CERT)
key=@ByteArray(-----BEGIN PRIVATE KEY-----CLIENT_KEY)
uniqueid=6fdf19c1a642f37e
width=1280
height=720

[hosts]
1\\hostname=OfficePC
1\\manualaddress=192.168.10.50
1\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----HOST_CERT)
size=1
";
        let cfg = StreamLaunchConfig {
            host: "192.168.10.50".into(),
            app: "Desktop".into(),
            width: 1920,
            height: 1080,
            fps: 120,
            bitrate_kbps: 60_000,
            video_codec: VideoCodec::Hevc,
            yuv444: true,
            force_hardware_decode: true,
            window_mode: WindowMode::BorderlessFullscreen,
            game_opts: true,
            absolute_mouse: true,
            capture_sys_keys_fullscreen: true,
            vsync: true,
            frame_pacing: false,
            packet_size: None,
            adjustments_notes: vec![],
        };
        let merged = merge_general_section(existing, &render_moonlight_ini(&cfg));
        assert!(merged.contains("certificate=@ByteArray(-----BEGIN CERTIFICATE-----CLIENT_CERT)"));
        assert!(merged.contains("key=@ByteArray(-----BEGIN PRIVATE KEY-----CLIENT_KEY)"));
        assert!(merged.contains("uniqueid=6fdf19c1a642f37e"));
        assert!(merged.contains("width=1920"));
        assert!(merged.contains("yuv444=true"));
        assert!(merged.contains("gameopts=true"));
        assert!(merged.contains("[hosts]"));
        assert!(merged.contains("1\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----HOST_CERT)"));
        assert!(!merged.contains("width=1280"));

        // Verify real Moonlight v6.2.0 pairing detection using `srvcert=` + client cert/key
        let tmp = std::env::temp_dir().join(format!("finedesk_ml_ini_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let ini_path = portable_ini_path(&tmp);
        fs::create_dir_all(ini_path.parent().unwrap()).unwrap();
        fs::write(&ini_path, &merged).unwrap();
        assert!(is_host_paired_in_ini(&tmp, "192.168.10.50"));
        assert!(!is_host_paired_in_ini(&tmp, "192.168.10.99"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn binds_working_directory_and_cli_flags() {
        let dir = Path::new(r"D:\FineDesk\runtime\moonlight");
        let cfg = StreamLaunchConfig {
            host: "100.64.0.2".into(),
            app: "Desktop".into(),
            width: 1920,
            height: 1080,
            fps: 120,
            bitrate_kbps: 60_000,
            video_codec: VideoCodec::Hevc,
            yuv444: true,
            force_hardware_decode: true,
            window_mode: WindowMode::BorderlessFullscreen,
            game_opts: true,
            absolute_mouse: true,
            capture_sys_keys_fullscreen: true,
            vsync: true,
            frame_pacing: false,
            packet_size: Some(1024),
            adjustments_notes: vec![],
        };
        let spec = build_stream_launch_spec(dir, &cfg);
        assert_eq!(spec.working_dir, dir);
        assert!(spec.args.contains(&"--yuv444".to_string()));
        assert!(spec.args.contains(&"borderless".to_string()));
        assert!(spec.args.contains(&"HEVC".to_string()));
        assert!(spec.args.contains(&"--audio-config".to_string()));
        assert!(spec.args.contains(&"stereo".to_string()));
        assert!(spec.args.contains(&"--no-mute-on-focus-loss".to_string()));
        assert!(spec.args.contains(&"--no-frame-pacing".to_string()));
        assert!(spec.args.windows(2).any(|w| w == ["--packet-size", "1024"]));
    }

    #[test]
    fn removes_single_temp_host_while_preserving_other_hosts_and_certs() {
        let existing = "\
[General]
certificate=@ByteArray(-----BEGIN CERTIFICATE-----CLIENT_CERT)
key=@ByteArray(-----BEGIN PRIVATE KEY-----CLIENT_KEY)
width=1920

[hosts]
1\\hostname=TempHost
1\\localaddress=192.168.1.88
1\\manualaddress=192.168.1.88
1\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----TEMP_CERT)
size=2
1\\apps\\1\\name=Desktop
1\\apps\\size=1
2\\hostname=PermanentPC
2\\localaddress=192.168.10.50
2\\manualaddress=192.168.10.50
2\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----PERM_CERT)

[gcmapping]
size=0
";
        let (updated, removed) = strip_host_from_ini_content(existing, "192.168.1.88", None);
        assert!(removed);
        assert!(updated.contains("certificate=@ByteArray(-----BEGIN CERTIFICATE-----CLIENT_CERT)"));
        assert!(updated.contains("size=1"));
        assert!(!updated.contains("192.168.1.88"));
        assert!(!updated.contains("TEMP_CERT"));
        assert!(updated.contains("1\\hostname=PermanentPC"));
        assert!(updated.contains("1\\manualaddress=192.168.10.50"));
        assert!(updated.contains("1\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----PERM_CERT)"));
        assert!(updated.contains("[gcmapping]"));

        // Removing a non-existent host returns false cleanly
        let (_, removed_again) = strip_host_from_ini_content(&updated, "192.168.1.88", None);
        assert!(!removed_again);
    }

    #[test]
    fn removes_dual_ip_stale_entries_sharing_same_sunshine_uuid() {
        let existing = "\
[General]
certificate=@ByteArray(-----BEGIN CERTIFICATE-----CLIENT_CERT)
key=@ByteArray(-----BEGIN PRIVATE KEY-----CLIENT_KEY)

[hosts]
size=2
1\\hostname=OfficePC
1\\uuid=AAAA-1111-BBBB-2222
1\\manualaddress=192.168.10.29
1\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----STALE_CERT)
2\\hostname=OtherPC
2\\uuid=CCCC-3333-DDDD-4444
2\\manualaddress=100.64.2.99
2\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----OTHER_CERT)
";
        let (updated, removed) = strip_host_from_ini_content(
            existing,
            "100.64.2.119",
            Some("aaaa-1111-bbbb-2222"),
        );
        assert!(removed);
        assert!(!updated.contains("192.168.10.29"));
        assert!(!updated.contains("STALE_CERT"));
        assert!(updated.contains("size=1"));
        assert!(updated.contains("1\\hostname=OtherPC"));
        assert!(updated.contains("1\\manualaddress=100.64.2.99"));
    }

    #[test]
    fn ensure_portable_base_config_disables_mdns_while_preserving_existing_certs_and_hosts() {
        let tmp = std::env::temp_dir().join(format!("finedesk_ml_base_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        // First call on fresh dir creates portable.dat + Moonlight.ini with mdns=false
        let ini_path = ensure_portable_base_config(&tmp).expect("create base config");
        assert!(tmp.join("portable.dat").is_file());
        let first = fs::read_to_string(&ini_path).unwrap();
        assert!(first.contains("mdns=false"));
        assert!(first.contains("detectnetblocking=false"));

        // Second call preserves client cert/key and paired hosts
        let with_cert = format!(
            "[General]\ncertificate=@ByteArray(CERT_DATA)\nkey=@ByteArray(KEY_DATA)\nmdns=true\n\n[hosts]\n1\\manualaddress=192.168.10.50\n1\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----X)\nsize=1\n"
        );
        fs::write(&ini_path, with_cert).unwrap();
        ensure_portable_base_config(&tmp).expect("update base config");
        let second = fs::read_to_string(&ini_path).unwrap();
        assert!(second.contains("mdns=false"));
        assert!(!second.contains("mdns=true"));
        assert!(second.contains("certificate=@ByteArray(CERT_DATA)"));
        assert!(second.contains("key=@ByteArray(KEY_DATA)"));
        assert!(second.contains("1\\manualaddress=192.168.10.50"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
