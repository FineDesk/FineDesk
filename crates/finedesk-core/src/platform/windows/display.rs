use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    CDS_TYPE, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL, DISPLAY_DEVICEW,
    DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_PRIMARY_DEVICE, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT,
    DM_PELSWIDTH, DM_POSITION, EDS_RAWMODE, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE,
    EnumDisplayDevicesW, EnumDisplaySettingsExW,
};
use windows::core::PCWSTR;

use crate::model::DisplayModeInfo;

const VIRTUAL_DISPLAY_KEYWORDS: [&str; 6] = [
    "iddsampledriver",
    "virtual display",
    "parsec virtual",
    "sudomaker",
    "indirect display",
    "meta virtual",
];

fn utf16_array_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..len])
        .to_string_lossy()
        .trim()
        .to_string()
}

pub fn probe_displays() -> Vec<DisplayModeInfo> {
    let mut results = Vec::new();
    let mut dev_idx = 0u32;

    loop {
        let mut device = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };

        let ok = unsafe { EnumDisplayDevicesW(PCWSTR::null(), dev_idx, &mut device, 0) };
        if !ok.as_bool() {
            break;
        }
        dev_idx += 1;

        let state_flags = device.StateFlags;
        if (state_flags & DISPLAY_DEVICE_ACTIVE).0 == 0 {
            continue;
        }

        let is_primary = (state_flags & DISPLAY_DEVICE_PRIMARY_DEVICE).0 != 0;
        let device_name = utf16_array_to_string(&device.DeviceName);
        let adapter_string = utf16_array_to_string(&device.DeviceString);

        // Try reading monitor friendly name attached to this display output
        let mut monitor = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        let monitor_ok = unsafe {
            EnumDisplayDevicesW(PCWSTR(device.DeviceName.as_ptr()), 0, &mut monitor, 0)
        };
        let monitor_string = if monitor_ok.as_bool() {
            utf16_array_to_string(&monitor.DeviceString)
        } else {
            String::new()
        };

        let short_id = device_name
            .trim_start_matches(r"\\.\")
            .to_string();
        let friendly_name = if !monitor_string.is_empty()
            && !monitor_string.eq_ignore_ascii_case("Generic PnP Monitor")
            && !monitor_string.eq_ignore_ascii_case("通用即插即用监视器")
        {
            format!("{short_id} · {monitor_string}")
        } else {
            format!("{short_id} ({adapter_string})")
        };

        let lower_combined = format!("{} {}", adapter_string, monitor_string).to_lowercase();
        let suspected_virtual_display = VIRTUAL_DISPLAY_KEYWORDS
            .iter()
            .any(|kw| lower_combined.contains(kw));

        let mut cur_mode = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let has_current = unsafe {
            EnumDisplaySettingsExW(
                PCWSTR(device.DeviceName.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut cur_mode,
                EDS_RAWMODE,
            )
            .as_bool()
        };

        let (current_width, current_height, current_refresh_hz) = if has_current {
            (
                cur_mode.dmPelsWidth,
                cur_mode.dmPelsHeight,
                cur_mode.dmDisplayFrequency,
            )
        } else {
            (0, 0, 60)
        };

        let mut max_refresh_hz = current_refresh_hz.max(60);
        let mut max_refresh_at_1080p_hz: Option<u32> = None;

        let mut mode_idx = 0u32;
        loop {
            let mut mode = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            let ok_mode = unsafe {
                EnumDisplaySettingsExW(
                    PCWSTR(device.DeviceName.as_ptr()),
                    ENUM_DISPLAY_SETTINGS_MODE(mode_idx),
                    &mut mode,
                    EDS_RAWMODE,
                )
                .as_bool()
            };
            if !ok_mode {
                break;
            }
            mode_idx += 1;

            if mode.dmDisplayFrequency > max_refresh_hz && mode.dmDisplayFrequency <= 1000 {
                max_refresh_hz = mode.dmDisplayFrequency;
            }
            if mode.dmPelsWidth == 1920 && mode.dmPelsHeight == 1080 {
                let hz = mode.dmDisplayFrequency;
                max_refresh_at_1080p_hz = Some(
                    max_refresh_at_1080p_hz
                        .map(|prev| prev.max(hz))
                        .unwrap_or(hz),
                );
            }
        }

        results.push(DisplayModeInfo {
            device_name,
            friendly_name,
            is_primary,
            current_width,
            current_height,
            current_refresh_hz,
            max_refresh_hz,
            max_refresh_at_1080p_hz,
            suspected_virtual_display,
        });
    }

    results.sort_by(|a, b| b.is_primary.cmp(&a.is_primary));
    results
}

/// Fast active display counter (<1ms, skips full refresh-rate mode enumeration).
/// Counts active non-mirroring desktop monitors clamped to `1..=6`.
pub fn count_active_displays() -> u8 {
    const DISPLAY_DEVICE_MIRRORING_DRIVER_BIT: u32 = 0x0000_0008;
    let mut count: u8 = 0;
    let mut dev_idx = 0u32;

    loop {
        let mut device = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        let ok = unsafe { EnumDisplayDevicesW(PCWSTR::null(), dev_idx, &mut device, 0) };
        if !ok.as_bool() {
            break;
        }
        dev_idx += 1;

        let flags = device.StateFlags;
        if (flags & DISPLAY_DEVICE_ACTIVE).0 == 0 {
            continue;
        }
        if (flags.0 & DISPLAY_DEVICE_MIRRORING_DRIVER_BIT) != 0 {
            continue;
        }
        count = count.saturating_add(1);
    }

    count.clamp(1, 6)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedDisplayOriginal {
    pub device_name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub pos_x: i32,
    pub pos_y: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DisplaySyncOutcome {
    pub changed: bool,
    pub device_name: Option<String>,
    pub applied_width: Option<u32>,
    pub applied_height: Option<u32>,
    pub applied_refresh_hz: Option<u32>,
    pub message: String,
}

static SYNCED_DISPLAY_ORIGINALS: OnceLock<Mutex<BTreeMap<String, SyncedDisplayOriginal>>> =
    OnceLock::new();

fn synced_originals_map() -> &'static Mutex<BTreeMap<String, SyncedDisplayOriginal>> {
    SYNCED_DISPLAY_ORIGINALS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Choose the highest supported refresh rate `<= target_fps` for a given resolution;
/// if every supported rate exceeds `target_fps`, pick the lowest supported rate.
pub fn pick_best_refresh_for_resolution(supported_hz: &[u32], target_fps: u32) -> Option<u32> {
    let valid: Vec<u32> = supported_hz
        .iter()
        .copied()
        .filter(|&hz| hz >= 24 && hz <= 1000)
        .collect();
    if valid.is_empty() {
        return None;
    }
    let cap = target_fps.max(30);
    valid
        .iter()
        .copied()
        .filter(|&hz| hz <= cap)
        .max()
        .or_else(|| valid.iter().copied().min())
}

/// Keep a secondary monitor flush against the primary monitor's boundary (`x = 0` or `y = 0`)
/// when shrinking/growing resolution so no dead cursor gap appears between monitors.
pub fn compute_adjusted_position(
    old_x: i32,
    old_y: i32,
    old_w: u32,
    old_h: u32,
    new_w: u32,
    new_h: u32,
) -> (i32, i32) {
    let new_x = if old_x < 0 && old_x.saturating_add(old_w as i32) == 0 {
        -(new_w as i32)
    } else {
        old_x
    };
    let new_y = if old_y < 0 && old_y.saturating_add(old_h as i32) == 0 {
        -(new_h as i32)
    } else {
        old_y
    };
    (new_x, new_y)
}

pub fn has_synced_displays() -> bool {
    synced_originals_map()
        .lock()
        .map(|g| !g.is_empty())
        .unwrap_or(false)
}

/// Temporarily match secondary monitor `monitor_index` (1-based, aligned with `probe_displays()`
/// where Monitor 1 is Primary and Monitor 2..=6 are secondary displays) to `target_width x target_height`
/// without writing to the Windows registry (`dwflags = 0`). Primary monitor is intentionally left to
/// Sunshine's own Display Device (`dd`) lifecycle to avoid conflicting reverts.
pub fn sync_secondary_display_mode(
    monitor_index: u8,
    target_width: u32,
    target_height: u32,
    target_fps: u32,
) -> Result<DisplaySyncOutcome, String> {
    if monitor_index == 0 || monitor_index > 6 {
        return Err(format!("无效显示器序号: {monitor_index}"));
    }
    if target_width < 640 || target_height < 480 || target_width > 7680 || target_height > 4320 {
        return Err(format!("无效目标分辨率: {target_width}x{target_height}"));
    }

    let displays = probe_displays();
    let idx = (monitor_index as usize).saturating_sub(1);
    let Some(target) = displays.get(idx) else {
        return Ok(DisplaySyncOutcome {
            changed: false,
            device_name: None,
            applied_width: None,
            applied_height: None,
            applied_refresh_hz: None,
            message: format!("未检测到 {monitor_index} 号显示器，跳过分辨率匹配"),
        });
    };

    if target.is_primary {
        return Ok(DisplaySyncOutcome {
            changed: false,
            device_name: Some(target.device_name.clone()),
            applied_width: Some(target.current_width),
            applied_height: Some(target.current_height),
            applied_refresh_hz: Some(target.current_refresh_hz),
            message: "1 号主屏由画面引擎自动管理，无需重复调整".into(),
        });
    }

    let dev_wide = to_wide_null(&target.device_name);
    let mut cur_mode = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let has_cur = unsafe {
        EnumDisplaySettingsExW(
            PCWSTR(dev_wide.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut cur_mode,
            EDS_RAWMODE,
        )
        .as_bool()
    };
    if !has_cur {
        return Err(format!("无法读取 {} 当前显示模式", target.device_name));
    }

    if cur_mode.dmPelsWidth == target_width && cur_mode.dmPelsHeight == target_height {
        return Ok(DisplaySyncOutcome {
            changed: false,
            device_name: Some(target.device_name.clone()),
            applied_width: Some(cur_mode.dmPelsWidth),
            applied_height: Some(cur_mode.dmPelsHeight),
            applied_refresh_hz: Some(cur_mode.dmDisplayFrequency),
            message: format!(
                "{monitor_index} 号屏已处于 {target_width}x{target_height}@{}Hz",
                cur_mode.dmDisplayFrequency
            ),
        });
    }

    // Enumerate supported 32-bit modes matching target_width x target_height
    let mut matching_hz = Vec::new();
    let mut mode_idx = 0u32;
    loop {
        let mut m = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let ok = unsafe {
            EnumDisplaySettingsExW(
                PCWSTR(dev_wide.as_ptr()),
                ENUM_DISPLAY_SETTINGS_MODE(mode_idx),
                &mut m,
                EDS_RAWMODE,
            )
            .as_bool()
        };
        if !ok {
            break;
        }
        mode_idx += 1;
        if m.dmPelsWidth == target_width
            && m.dmPelsHeight == target_height
            && (m.dmBitsPerPel == 32 || m.dmBitsPerPel == 0)
        {
            matching_hz.push(m.dmDisplayFrequency);
        }
    }

    let Some(chosen_hz) = pick_best_refresh_for_resolution(&matching_hz, target_fps) else {
        return Ok(DisplaySyncOutcome {
            changed: false,
            device_name: Some(target.device_name.clone()),
            applied_width: Some(cur_mode.dmPelsWidth),
            applied_height: Some(cur_mode.dmPelsHeight),
            applied_refresh_hz: Some(cur_mode.dmDisplayFrequency),
            message: format!(
                "{monitor_index} 号屏硬件不支持 {target_width}x{target_height}，保持原分辨率"
            ),
        });
    };

    let (old_x, old_y) = unsafe {
        (
            cur_mode.Anonymous1.Anonymous2.dmPosition.x,
            cur_mode.Anonymous1.Anonymous2.dmPosition.y,
        )
    };
    let original = SyncedDisplayOriginal {
        device_name: target.device_name.clone(),
        width: cur_mode.dmPelsWidth,
        height: cur_mode.dmPelsHeight,
        refresh_hz: cur_mode.dmDisplayFrequency,
        pos_x: old_x,
        pos_y: old_y,
    };

    let (new_x, new_y) = compute_adjusted_position(
        old_x,
        old_y,
        cur_mode.dmPelsWidth,
        cur_mode.dmPelsHeight,
        target_width,
        target_height,
    );

    let mut next_mode = cur_mode;
    next_mode.dmPelsWidth = target_width;
    next_mode.dmPelsHeight = target_height;
    next_mode.dmDisplayFrequency = chosen_hz;
    next_mode.Anonymous1.Anonymous2.dmPosition.x = new_x;
    next_mode.Anonymous1.Anonymous2.dmPosition.y = new_y;
    next_mode.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_POSITION;

    // Temporary in-memory mode (dwflags = 0, NEVER writes registry)
    let mut rc = unsafe {
        ChangeDisplaySettingsExW(
            PCWSTR(dev_wide.as_ptr()),
            Some(&next_mode),
            Some(HWND::default()),
            CDS_TYPE(0),
            None,
        )
    };
    if rc != DISP_CHANGE_SUCCESSFUL {
        // Fallback: retry without position move in case a display driver rejects combined temp reposition
        next_mode.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
        rc = unsafe {
            ChangeDisplaySettingsExW(
                PCWSTR(dev_wide.as_ptr()),
                Some(&next_mode),
                Some(HWND::default()),
                CDS_TYPE(0),
                None,
            )
        };
    }

    if rc != DISP_CHANGE_SUCCESSFUL {
        return Err(format!(
            "临时切换 {monitor_index} 号屏（{}）至 {target_width}x{target_height}@{chosen_hz}Hz 失败（DISP_CHANGE={}）",
            target.device_name, rc.0
        ));
    }

    // Record true pre-stream original ONLY on first modification of this device
    if let Ok(mut guard) = synced_originals_map().lock() {
        guard
            .entry(target.device_name.clone())
            .or_insert(original);
    }

    Ok(DisplaySyncOutcome {
        changed: true,
        device_name: Some(target.device_name.clone()),
        applied_width: Some(target_width),
        applied_height: Some(target_height),
        applied_refresh_hz: Some(chosen_hz),
        message: format!(
            "已将 {monitor_index} 号屏临时匹配至 {target_width}x{target_height}@{chosen_hz}Hz（断开远控后自动还原）"
        ),
    })
}

/// Restore every secondary display previously resized by `sync_secondary_display_mode`
/// back to its original resolution, refresh rate, and virtual desktop position.
pub fn restore_all_synced_displays() -> usize {
    let entries: Vec<SyncedDisplayOriginal> = {
        let Ok(mut guard) = synced_originals_map().lock() else {
            return 0;
        };
        if guard.is_empty() {
            return 0;
        }
        let drained: Vec<_> = guard.values().cloned().collect();
        guard.clear();
        drained
    };

    let mut restored = 0usize;
    for orig in entries {
        let dev_wide = to_wide_null(&orig.device_name);
        let mut dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let has_cur = unsafe {
            EnumDisplaySettingsExW(
                PCWSTR(dev_wide.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut dm,
                EDS_RAWMODE,
            )
            .as_bool()
        };
        if !has_cur {
            continue;
        }
        dm.dmPelsWidth = orig.width;
        dm.dmPelsHeight = orig.height;
        dm.dmDisplayFrequency = orig.refresh_hz;
        dm.Anonymous1.Anonymous2.dmPosition.x = orig.pos_x;
        dm.Anonymous1.Anonymous2.dmPosition.y = orig.pos_y;
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_POSITION;

        let mut rc = unsafe {
            ChangeDisplaySettingsExW(
                PCWSTR(dev_wide.as_ptr()),
                Some(&dm),
                Some(HWND::default()),
                CDS_TYPE(0),
                None,
            )
        };
        if rc != DISP_CHANGE_SUCCESSFUL {
            dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
            rc = unsafe {
                ChangeDisplaySettingsExW(
                    PCWSTR(dev_wide.as_ptr()),
                    Some(&dm),
                    Some(HWND::default()),
                    CDS_TYPE(0),
                    None,
                )
            };
        }
        if rc == DISP_CHANGE_SUCCESSFUL {
            restored += 1;
        }
    }
    restored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_highest_supported_refresh_up_to_target_fps() {
        let rates = vec![50, 59, 60, 75, 100];
        assert_eq!(pick_best_refresh_for_resolution(&rates, 120), Some(100));
        assert_eq!(pick_best_refresh_for_resolution(&rates, 60), Some(60));
        assert_eq!(pick_best_refresh_for_resolution(&rates, 30), Some(50));
        assert_eq!(pick_best_refresh_for_resolution(&[], 60), None);
    }

    #[test]
    fn adjusts_left_and_top_adjacent_secondary_positions_without_gap() {
        // Secondary 2560x1440 directly left of primary (0,0) -> shrink to 1920x1080
        assert_eq!(
            compute_adjusted_position(-2560, 0, 2560, 1440, 1920, 1080),
            (-1920, 0)
        );
        // Secondary directly above primary -> shrink height to 1080
        assert_eq!(
            compute_adjusted_position(0, -1440, 2560, 1440, 1920, 1080),
            (0, -1080)
        );
        // Secondary to the right of primary -> origin stays pinned at primary right edge
        assert_eq!(
            compute_adjusted_position(1920, 0, 2560, 1440, 1920, 1080),
            (1920, 0)
        );
    }
}
