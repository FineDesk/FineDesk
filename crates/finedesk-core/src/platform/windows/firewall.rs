use std::net::{SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::Duration;

use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows::core::w;

use crate::model::RdpAuditStatus;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const FINEDESK_RDP_RULE_NAME: &str = "FineDesk-RDP-TailscaleOnly";
pub const FINEDESK_PAIRING_BRIDGE_RULE_NAME: &str = "FineDesk-PairingBridge-TailscaleOnly";
pub const FINEDESK_MOONLIGHT_RULE_NAME: &str = "FineDesk-Moonlight-Client";

fn read_rdp_enabled_flag() -> bool {
    let mut hkey = HKEY::default();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\Terminal Server"),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if opened.is_err() {
        return false;
    }

    let mut val = 1u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let mut ty = REG_VALUE_TYPE::default();
    let res = unsafe {
        RegQueryValueExW(
            hkey,
            w!("fDenyTSConnections"),
            None,
            Some(&mut ty),
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut len),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    res.is_ok() && val == 0
}

fn check_3389_listening() -> bool {
    let addr: SocketAddr = "127.0.0.1:3389".parse().unwrap();
    TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgeFirewallScope {
    None,
    TailscaleOnly,
    TailscaleAndLan,
}

fn check_named_tailscale_firewall_rule(rule_name: &str) -> bool {
    let out = Command::new("netsh")
        .args([
            "advfirewall",
            "firewall",
            "show",
            "rule",
            &format!("name={rule_name}"),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    match out {
        Ok(o) if o.status.success() => {
            let stdout = String::from_utf8_lossy(&o.stdout);
            stdout.contains("100.64.0.0/10")
                || stdout.contains("100.64.0.0/255.192.0.0")
                || stdout.contains("100.64.0.0-100.127.255.255")
        }
        _ => false,
    }
}

pub fn check_pairing_bridge_firewall_scope() -> BridgeFirewallScope {
    let out = Command::new("netsh")
        .args([
            "advfirewall",
            "firewall",
            "show",
            "rule",
            &format!("name={FINEDESK_PAIRING_BRIDGE_RULE_NAME}"),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    match out {
        Ok(o) if o.status.success() => {
            let stdout = String::from_utf8_lossy(&o.stdout);
            let has_ts = stdout.contains("100.64.0.0/10")
                || stdout.contains("100.64.0.0/255.192.0.0")
                || stdout.contains("100.64.0.0-100.127.255.255");
            if !has_ts {
                return BridgeFirewallScope::None;
            }
            let has_lan = stdout.contains("192.168.0.0")
                || stdout.contains("10.0.0.0")
                || stdout.contains("172.16.0.0");
            if has_lan {
                BridgeFirewallScope::TailscaleAndLan
            } else {
                BridgeFirewallScope::TailscaleOnly
            }
        }
        _ => BridgeFirewallScope::None,
    }
}

pub fn check_pairing_bridge_firewall_rule() -> bool {
    check_pairing_bridge_firewall_scope() != BridgeFirewallScope::None
}

pub fn probe_rdp_status() -> RdpAuditStatus {
    let enabled_in_registry = read_rdp_enabled_flag();
    let port_3389_listening = check_3389_listening();
    let scoped_firewall_rule_present = check_named_tailscale_firewall_rule(FINEDESK_RDP_RULE_NAME);
    // PROJECT_SEED.md #7: Never force-restart protected TermService; prompt user to reboot once if needed.
    let reboot_hint_needed = enabled_in_registry && !port_3389_listening;

    RdpAuditStatus {
        enabled_in_registry,
        port_3389_listening,
        scoped_firewall_rule_present,
        reboot_hint_needed,
    }
}
