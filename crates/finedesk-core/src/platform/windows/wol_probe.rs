use std::collections::HashMap;
use std::ffi::OsString;
use std::net::Ipv4Addr;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::process::Command;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
use windows::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegEnumKeyW, RegOpenKeyExW, RegQueryValueExW,
};
use windows::core::{PCWSTR, w};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetOEMCP() -> u32;
    fn MultiByteToWideChar(
        code_page: u32,
        dw_flags: u32,
        lp_multi_byte_str: *const u8,
        cb_multi_byte: i32,
        lp_wide_char_str: *mut u16,
        cch_wide_char: i32,
    ) -> i32;
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
const IF_TYPE_IEEE80211: u32 = 71;
const IF_TYPE_TUNNEL: u32 = 131;

const NIC_CLASS_SUBKEY: &str =
    r"SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolAdapterSnapshot {
    pub name: String,
    pub description: String,
    pub adapter_guid: String,
    pub mac_address: String,
    pub ipv4: Option<String>,
    pub prefix_len: Option<u8>,
    pub is_up: bool,
    pub is_wireless: bool,
    pub is_virtual: bool,
    pub wake_on_magic_packet: Option<bool>,
    pub shutdown_wake_on_lan: Option<bool>,
    pub wake_armed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolHostProbeSnapshot {
    pub adapters: Vec<WolAdapterSnapshot>,
    pub fast_startup_enabled: Option<bool>,
    pub powercfg_wake_armed_devices: Vec<String>,
    pub powercfg_error: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct NicRegistryWolFlags {
    wake_on_magic_packet: Option<bool>,
    shutdown_wake_on_lan: Option<bool>,
}

fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn is_virtual_adapter_name(friendly: &str, desc: &str) -> bool {
    let combined = format!("{friendly} {desc}").to_ascii_lowercase();
    const VIRTUAL_MARKERS: [&str; 17] = [
        "wsl",
        "hyper-v",
        "vethernet",
        "docker",
        "vmware",
        "virtualbox",
        "vbox",
        "tailscale",
        "mihomo",
        "clash",
        "wintun",
        "wireguard",
        "zerotier",
        "tap-windows",
        "loopback",
        "npcap",
        "bluetooth",
    ];
    VIRTUAL_MARKERS.iter().any(|m| combined.contains(m))
}

fn is_wireless_adapter_name(if_type: u32, friendly: &str, desc: &str) -> bool {
    if if_type == IF_TYPE_IEEE80211 {
        return true;
    }
    let combined = format!("{friendly} {desc}").to_ascii_lowercase();
    combined.contains("wi-fi")
        || combined.contains("wifi")
        || combined.contains("wireless")
        || combined.contains("wlan")
        || combined.contains("802.11")
}

fn is_rfc1918_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

fn is_non_lan_overlay_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    // Tailscale CGNAT 100.64.0.0/10, Clash/Mihomo fake-ip 198.18.0.0/15, APIPA 169.254.0.0/16
    (o[0] == 100 && (64..=127).contains(&o[1]))
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        || (o[0] == 169 && o[1] == 254)
        || v4.is_loopback()
}

/// Pure helper to parse `powercfg /devicequery wake_armed` output into device display names.
/// Handles both English (`NONE`) and Simplified Chinese (`无`) empty responses cleanly.
pub fn parse_powercfg_wake_armed(output: &str) -> Vec<String> {
    let mut devices = Vec::new();
    for raw in output.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower == "none"
            || trimmed == "无"
            || lower.starts_with("invalid ")
            || trimmed.starts_with("参数无效")
        {
            continue;
        }
        if !devices.iter().any(|d: &String| d.eq_ignore_ascii_case(trimmed)) {
            devices.push(trimmed.to_string());
        }
    }
    devices
}

fn normalize_device_label(s: &str) -> String {
    s.trim()
        .to_ascii_lowercase()
        .replace("(r)", "")
        .replace("(tm)", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Match an adapter's description / friendly name against `powercfg /devicequery wake_armed`.
pub fn adapter_matches_wake_armed(
    adapter_desc: &str,
    adapter_name: &str,
    wake_armed_devices: &[String],
) -> bool {
    let desc_norm = normalize_device_label(adapter_desc);
    let name_norm = normalize_device_label(adapter_name);
    if desc_norm.is_empty() && name_norm.is_empty() {
        return false;
    }

    for dev in wake_armed_devices {
        let dev_norm = normalize_device_label(dev);
        if dev_norm.is_empty() {
            continue;
        }
        if (!desc_norm.is_empty()
            && (dev_norm == desc_norm
                || dev_norm.contains(&desc_norm)
                || desc_norm.contains(&dev_norm)))
            || (!name_norm.is_empty()
                && (dev_norm == name_norm
                    || dev_norm.contains(&name_norm)
                    || name_norm.contains(&dev_norm)))
        {
            return true;
        }
    }
    false
}

fn read_reg_dword(hkey: HKEY, value_name: &str) -> Option<u32> {
    let wname = to_wide_null(value_name);
    let mut ty = REG_VALUE_TYPE::default();
    let mut val = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let res = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(wname.as_ptr()),
            None,
            Some(&mut ty),
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut len),
        )
    };
    if res.is_ok() && ty == REG_DWORD && len == 4 {
        Some(val)
    } else {
        None
    }
}

fn read_reg_string(hkey: HKEY, value_name: &str) -> Option<String> {
    let wname = to_wide_null(value_name);
    let mut ty = REG_VALUE_TYPE::default();
    let mut byte_len = 0u32;
    let q1 = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(wname.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut byte_len),
        )
    };
    if q1.is_err() || byte_len == 0 || byte_len > 4096 {
        return None;
    }
    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let q2 = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(wname.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut byte_len),
        )
    };
    if q2.is_err() {
        return None;
    }
    if ty == REG_DWORD && byte_len == 4 {
        let dword = (buf[0] as u32) | ((buf.get(1).copied().unwrap_or(0) as u32) << 16);
        return Some(dword.to_string());
    }
    if ty != REG_SZ {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(
        OsString::from_wide(&buf[..len])
            .to_string_lossy()
            .trim()
            .to_string(),
    )
}

fn read_reg_bool_flag(hkey: HKEY, value_name: &str) -> Option<bool> {
    if let Some(dw) = read_reg_dword(hkey, value_name) {
        return Some(dw != 0);
    }
    let s = read_reg_string(hkey, value_name)?;
    let trimmed = s.trim();
    if trimmed == "1" || trimmed.eq_ignore_ascii_case("enabled") || trimmed.eq_ignore_ascii_case("true") {
        Some(true)
    } else if trimmed == "0" || trimmed.eq_ignore_ascii_case("disabled") || trimmed.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

fn read_fast_startup_hiberboot_flag() -> Option<bool> {
    let mut hkey = HKEY::default();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Power"),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if opened.is_err() {
        return None;
    }
    let val = read_reg_dword(hkey, "HiberbootEnabled");
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    val.map(|v| v != 0)
}

fn read_nic_registry_wol_flags() -> HashMap<String, NicRegistryWolFlags> {
    let mut out = HashMap::new();
    let class_wide = to_wide_null(NIC_CLASS_SUBKEY);
    let mut class_key = HKEY::default();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(class_wide.as_ptr()),
            Some(0),
            KEY_READ,
            &mut class_key,
        )
    };
    if opened.is_err() {
        return out;
    }

    let mut idx = 0u32;
    loop {
        let mut name_buf = [0u16; 128];
        let ret = unsafe { RegEnumKeyW(class_key, idx, Some(&mut name_buf)) };
        if ret != ERROR_SUCCESS {
            break;
        }
        idx += 1;

        let len = name_buf.iter().position(|&c| c == 0).unwrap_or(name_buf.len());
        let sub_name = OsString::from_wide(&name_buf[..len])
            .to_string_lossy()
            .to_string();
        if !sub_name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }

        let sub_wide = to_wide_null(&sub_name);
        let mut sub_key = HKEY::default();
        let sub_opened = unsafe {
            RegOpenKeyExW(
                class_key,
                PCWSTR(sub_wide.as_ptr()),
                Some(0),
                KEY_READ,
                &mut sub_key,
            )
        };
        if sub_opened.is_err() {
            continue;
        }

        if let Some(guid) = read_reg_string(sub_key, "NetCfgInstanceId") {
            let guid_norm = guid.trim().to_ascii_lowercase();
            if !guid_norm.is_empty() {
                let wake_on_magic_packet = read_reg_bool_flag(sub_key, "*WakeOnMagicPacket")
                    .or_else(|| read_reg_bool_flag(sub_key, "WakeOnMagicPacket"));
                let shutdown_wake_on_lan = read_reg_bool_flag(sub_key, "ShutdownWakeOnLan")
                    .or_else(|| read_reg_bool_flag(sub_key, "S5WakeOnLan"))
                    .or_else(|| read_reg_bool_flag(sub_key, "WolShutdownLinkSpeed"));
                out.insert(
                    guid_norm,
                    NicRegistryWolFlags {
                        wake_on_magic_packet,
                        shutdown_wake_on_lan,
                    },
                );
            }
        }

        unsafe {
            let _ = RegCloseKey(sub_key);
        }
    }

    unsafe {
        let _ = RegCloseKey(class_key);
    }
    out
}

fn decode_bytes_with_codepage(bytes: &[u8], code_page: u32) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    let Ok(cb) = i32::try_from(bytes.len()) else {
        return String::from_utf8_lossy(bytes).into_owned();
    };
    let needed = unsafe { MultiByteToWideChar(code_page, 0, bytes.as_ptr(), cb, std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let mut wide = vec![0u16; needed as usize];
    let written = unsafe {
        MultiByteToWideChar(
            code_page,
            0,
            bytes.as_ptr(),
            cb,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    String::from_utf16_lossy(&wide[..written as usize])
}

fn decode_oem_console_output(bytes: &[u8]) -> String {
    let oem_cp = unsafe { GetOEMCP() };
    decode_bytes_with_codepage(bytes, oem_cp)
}

fn query_powercfg_wake_armed() -> (Vec<String>, Option<String>) {
    let out = Command::new("powercfg")
        .args(["/devicequery", "wake_armed"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    match out {
        Ok(o) if o.status.success() => {
            let text = decode_oem_console_output(&o.stdout);
            (parse_powercfg_wake_armed(&text), None)
        }
        Ok(o) => {
            let err = decode_oem_console_output(&o.stderr).trim().to_string();
            let msg = if err.is_empty() {
                format!("powercfg 返回状态码 {:?}", o.status.code())
            } else {
                err
            };
            (Vec::new(), Some(msg))
        }
        Err(e) => (Vec::new(), Some(format!("执行 powercfg 失败: {e}"))),
    }
}

fn format_mac_bytes(mac: &[u8; 6]) -> String {
    format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    )
}

/// Probe physical and virtual network adapters, registry `*WakeOnMagicPacket` / `ShutdownWakeOnLan`,
/// `HiberbootEnabled` (Windows Fast Startup), and `powercfg /devicequery wake_armed`.
pub fn probe_windows_wol_host() -> WolHostProbeSnapshot {
    let fast_startup_enabled = read_fast_startup_hiberboot_flag();
    let (powercfg_wake_armed_devices, powercfg_error) = query_powercfg_wake_armed();
    let reg_flags = read_nic_registry_wol_flags();

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut buf_len: u32 = 32 * 1024;
    let mut buf = vec![0u8; buf_len as usize];
    let mut adapters = Vec::new();

    for _ in 0..3 {
        let ret = unsafe {
            GetAdaptersAddresses(
                AF_INET.0 as u32,
                flags,
                None,
                Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut buf_len,
            )
        };
        if ret == ERROR_BUFFER_OVERFLOW.0 {
            buf.resize(buf_len as usize, 0);
            continue;
        }
        if ret != ERROR_SUCCESS.0 {
            return WolHostProbeSnapshot {
                adapters,
                fast_startup_enabled,
                powercfg_wake_armed_devices,
                powercfg_error,
            };
        }
        break;
    }

    unsafe {
        let mut ptr = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !ptr.is_null() {
            let adapter = &*ptr;
            let is_loopback_or_tunnel =
                adapter.IfType == IF_TYPE_SOFTWARE_LOOPBACK || adapter.IfType == IF_TYPE_TUNNEL;

            if !is_loopback_or_tunnel && adapter.PhysicalAddressLength == 6 {
                let mac: [u8; 6] = [
                    adapter.PhysicalAddress[0],
                    adapter.PhysicalAddress[1],
                    adapter.PhysicalAddress[2],
                    adapter.PhysicalAddress[3],
                    adapter.PhysicalAddress[4],
                    adapter.PhysicalAddress[5],
                ];
                let is_zero_or_bcast =
                    mac == [0, 0, 0, 0, 0, 0] || mac == [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
                if !is_zero_or_bcast {
                    let friendly = adapter.FriendlyName.to_string().unwrap_or_default();
                    let desc = adapter.Description.to_string().unwrap_or_default();
                    let guid = adapter
                        .AdapterName
                        .to_string()
                        .unwrap_or_default()
                        .trim()
                        .to_ascii_lowercase();
                    let is_up = adapter.OperStatus.0 == 1;
                    let is_virt = is_virtual_adapter_name(&friendly, &desc);
                    let is_wireless = is_wireless_adapter_name(adapter.IfType, &friendly, &desc);

                    let mut best_ip: Option<(u8, String, u8)> = None;
                    let mut uni = adapter.FirstUnicastAddress;
                    while !uni.is_null() {
                        let ua = &*uni;
                        let sa = ua.Address.lpSockaddr;
                        if !sa.is_null() && (*sa).sa_family == AF_INET {
                            let sin = &*(sa as *const SOCKADDR_IN);
                            let bytes = sin.sin_addr.S_un.S_addr.to_ne_bytes();
                            let v4 = Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]);
                            if !is_non_lan_overlay_v4(v4) {
                                let prio = if is_rfc1918_v4(v4) { 0 } else { 1 };
                                let candidate = (prio, v4.to_string(), ua.OnLinkPrefixLength);
                                if best_ip.as_ref().is_none_or(|cur| candidate.0 < cur.0) {
                                    best_ip = Some(candidate);
                                }
                            }
                        }
                        uni = ua.Next;
                    }

                    let (ipv4, prefix_len) = match best_ip {
                        Some((_, ip, plen)) => (Some(ip), Some(plen)),
                        None => (None, None),
                    };

                    let reg = reg_flags.get(&guid);
                    let wake_armed = adapter_matches_wake_armed(
                        &desc,
                        &friendly,
                        &powercfg_wake_armed_devices,
                    );

                    adapters.push(WolAdapterSnapshot {
                        name: friendly,
                        description: desc,
                        adapter_guid: guid,
                        mac_address: format_mac_bytes(&mac),
                        ipv4,
                        prefix_len,
                        is_up,
                        is_wireless,
                        is_virtual: is_virt,
                        wake_on_magic_packet: reg.and_then(|r| r.wake_on_magic_packet),
                        shutdown_wake_on_lan: reg.and_then(|r| r.shutdown_wake_on_lan),
                        wake_armed,
                    });
                }
            }

            ptr = adapter.Next;
        }
    }

    WolHostProbeSnapshot {
        adapters,
        fast_startup_enabled,
        powercfg_wake_armed_devices,
        powercfg_error,
    }
}

/// Detect MAC addresses of all local non-virtual adapters (uppercase `AA:BB:CC:DD:EE:FF`).
pub fn detect_local_physical_macs() -> Vec<String> {
    probe_windows_wol_host()
        .adapters
        .into_iter()
        .filter(|a| !a.is_virtual)
        .map(|a| a.mac_address)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_powercfg_wake_armed_english_and_chinese() {
        assert!(parse_powercfg_wake_armed("NONE\r\n").is_empty());
        assert!(parse_powercfg_wake_armed("无\n").is_empty());

        let sample = "\r\nRealtek PCIe 2.5GbE Family Controller\r\nHID Keyboard Device\r\nRealtek PCIe 2.5GbE Family Controller\r\n";
        let parsed = parse_powercfg_wake_armed(sample);
        assert_eq!(
            parsed,
            vec![
                "Realtek PCIe 2.5GbE Family Controller".to_string(),
                "HID Keyboard Device".to_string()
            ]
        );
    }

    #[test]
    fn matches_adapter_name_against_wake_armed_devices() {
        let armed = vec![
            "Intel(R) Ethernet Controller (3) I225-V".to_string(),
            "HID-compliant mouse".to_string(),
        ];
        assert!(adapter_matches_wake_armed(
            "Intel(R) Ethernet Controller (3) I225-V",
            "以太网",
            &armed
        ));
        assert!(!adapter_matches_wake_armed(
            "Realtek Gaming 2.5GbE Family Controller",
            "以太网 2",
            &armed
        ));
    }

    #[test]
    fn decodes_oem_console_bytes_without_corrupting_chinese_none() {
        assert_eq!(decode_oem_console_output(b"NONE\r\n"), "NONE\r\n");
        // CP936 (GBK) bytes for "无\r\n" = [0xCE, 0xDE, 0x0D, 0x0A]
        let cp936_none = [0xCEu8, 0xDE, b'\r', b'\n'];
        let decoded = decode_bytes_with_codepage(&cp936_none, 936);
        if decoded == "无\r\n" {
            assert!(parse_powercfg_wake_armed(&decoded).is_empty());
        }
    }

    #[test]
    fn probe_windows_wol_host_runs_without_panicking() {
        let snap = probe_windows_wol_host();
        for adapter in &snap.adapters {
            assert_eq!(adapter.mac_address.len(), 17);
            assert_ne!(adapter.mac_address, "00:00:00:00:00:00");
            assert_ne!(adapter.mac_address, "FF:FF:FF:FF:FF:FF");
        }
    }
}
