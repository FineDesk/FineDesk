use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;

use windows::Win32::Graphics::Gdi::{
    DEVMODEW, DISPLAY_DEVICEW, DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_PRIMARY_DEVICE,
    EDS_RAWMODE, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE, EnumDisplayDevicesW,
    EnumDisplaySettingsExW,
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
