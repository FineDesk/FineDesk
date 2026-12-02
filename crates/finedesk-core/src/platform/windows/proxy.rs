use std::net::{IpAddr, ToSocketAddrs};
use std::os::windows::process::CommandExt;
use std::process::Command;

use crate::model::ProxyAuditStatus;
use crate::platform::RECOMMENDED_CLASH_SNIPPET;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const KNOWN_PROXY_EXES: [&str; 8] = [
    "mihomo.exe",
    "clash-verge.exe",
    "clash-nyanpasu.exe",
    "verge-mihomo.exe",
    "clash-meta.exe",
    "flclash.exe",
    "sing-box.exe",
    "v2rayn.exe",
];

fn detect_running_proxy_processes() -> Vec<String> {
    let output = Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let Ok(out) = output else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
    let mut detected = Vec::new();
    for exe in KNOWN_PROXY_EXES {
        if text.contains(exe) {
            detected.push(exe.to_string());
        }
    }
    detected
}

/// Check whether `controlplane.tailscale.com` resolves into Clash Fake-IP range `198.18.0.0/15`.
fn check_tailscale_fake_ip() -> (Option<String>, bool) {
    let Ok(addrs) = ("controlplane.tailscale.com", 443).to_socket_addrs() else {
        return (None, false);
    };

    for addr in addrs {
        if let IpAddr::V4(v4) = addr.ip() {
            let octets = v4.octets();
            let is_fake_ip = octets[0] == 198 && (octets[1] == 18 || octets[1] == 19);
            return (Some(v4.to_string()), is_fake_ip);
        }
    }
    (None, false)
}

pub fn probe_proxy_environment() -> ProxyAuditStatus {
    let proxy_process_detected = detect_running_proxy_processes();
    let (tailscale_dns_ip, fake_ip_hijack_detected) = check_tailscale_fake_ip();

    ProxyAuditStatus {
        proxy_process_detected,
        tailscale_dns_ip,
        fake_ip_hijack_detected,
        recommended_rules_snippet: RECOMMENDED_CLASH_SNIPPET.to_string(),
    }
}
