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
pub fn render_moonlight_ini(cfg: &StreamLaunchConfig) -> String {
    let lines = [
        "[General]".to_string(),
        format!("width={}", cfg.width),
        format!("height={}", cfg.height),
        format!("fps={}", cfg.fps),
        format!("bitrate={}", cfg.bitrate_kbps),
        "unlockbitrate=true".to_string(),
        "autoadjustbitrate=false".to_string(),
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

fn merge_general_section(existing: &str, fresh_general: &str) -> String {
    if existing.trim().is_empty() {
        return fresh_general.to_string();
    }

    let mut preserved_other_sections = Vec::new();
    let mut in_general = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_general = trimmed.eq_ignore_ascii_case("[General]");
            if !in_general {
                preserved_other_sections.push(line.to_string());
            }
            continue;
        }
        if !in_general {
            preserved_other_sections.push(line.to_string());
        }
    }

    if preserved_other_sections.is_empty() {
        fresh_general.to_string()
    } else {
        format!(
            "{}\n{}\n",
            fresh_general.trim_end(),
            preserved_other_sections.join("\n").trim_start()
        )
    }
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
        "--display-mode".to_string(),
        cfg.window_mode.moonlight_cli_arg().to_string(),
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
    ];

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

/// Check whether `Moonlight.ini` already contains a saved paired host entry matching `host`.
pub fn is_host_paired_in_ini(moonlight_dir: &Path, host: &str) -> bool {
    let ini = portable_ini_path(moonlight_dir);
    let Ok(content) = fs::read_to_string(ini) else {
        return false;
    };
    let needle = host.trim();
    if needle.is_empty() {
        return false;
    }
    content.contains(needle) && content.contains("servercert=")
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
        let existing = "[General]\nwidth=1280\nheight=720\n\n[hosts\\1]\nhostname=OfficePC\n";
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
            frame_pacing: true,
            adjustments_notes: vec![],
        };
        let merged = merge_general_section(existing, &render_moonlight_ini(&cfg));
        assert!(merged.contains("width=1920"));
        assert!(merged.contains("yuv444=true"));
        assert!(merged.contains("gameopts=true"));
        assert!(merged.contains("[hosts\\1]"));
        assert!(merged.contains("hostname=OfficePC"));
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
            frame_pacing: true,
            adjustments_notes: vec![],
        };
        let spec = build_stream_launch_spec(dir, &cfg);
        assert_eq!(spec.working_dir, dir);
        assert!(spec.args.contains(&"--yuv444".to_string()));
        assert!(spec.args.contains(&"borderless".to_string()));
        assert!(spec.args.contains(&"HEVC".to_string()));
    }
}
