use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};
use std::os::windows::process::CommandExt;
use std::process::Command;

use crate::model::ProxyAuditStatus;
use crate::platform::RECOMMENDED_CLASH_SNIPPET;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const KNOWN_PROXY_EXES: [&str; 10] = [
    "mihomo.exe",
    "clash-verge.exe",
    "clash-nyanpasu.exe",
    "verge-mihomo.exe",
    "clash-meta.exe",
    "flclash.exe",
    "sing-box.exe",
    "v2rayn.exe",
    "mesl_lite.exe",
    "mesl.exe",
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

fn is_fake_ip_tun_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 198 && (o[1] == 18 || o[1] == 19)
}

fn is_singbox_tun_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 172 && (o[1] == 18 || o[1] == 19)
}

/// Parse `route print -4` output to detect whether a proxy TUN virtual interface owns a default
/// IPv4 route (`0.0.0.0/0` or split-default `0.0.0.0/1` / `128.0.0.0/1`), which captures Tailscale's
/// outer WAN UDP packets even when `controlplane.tailscale.com` is not Fake-IP hijacked.
pub(crate) fn parse_route_table_for_proxy_tun(
    route_output: &str,
    proxy_running: bool,
) -> Option<String> {
    for raw_line in route_output.lines() {
        let cols: Vec<&str> = raw_line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let dest = cols[0];
        let mask = cols[1];
        let is_default_or_split = (dest == "0.0.0.0" && (mask == "0.0.0.0" || mask == "128.0.0.0"))
            || (dest == "128.0.0.0" && mask == "128.0.0.0");
        if !is_default_or_split {
            continue;
        }
        // Check both Gateway (col 2, if IPv4) and Interface (col 3)
        for token in [cols[3], cols[2]] {
            if let Ok(ip) = token.parse::<Ipv4Addr>() {
                if is_fake_ip_tun_v4(ip) || (proxy_running && is_singbox_tun_v4(ip)) {
                    return Some(ip.to_string());
                }
            }
        }
    }
    None
}

fn detect_proxy_tun_default_route(proxy_running: bool) -> (Option<String>, bool) {
    let output = Command::new("route")
        .args(["print", "-4"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let Ok(out) = output else {
        return (None, false);
    };
    let text = String::from_utf8_lossy(&out.stdout);
    match parse_route_table_for_proxy_tun(&text, proxy_running) {
        Some(ip) => (Some(ip), true),
        None => (None, false),
    }
}

pub fn probe_proxy_environment() -> ProxyAuditStatus {
    let proxy_process_detected = detect_running_proxy_processes();
    let (tailscale_dns_ip, fake_ip_hijack_detected) = check_tailscale_fake_ip();
    let (tun_interface_ip, tun_route_hijack_detected) =
        detect_proxy_tun_default_route(!proxy_process_detected.is_empty());

    ProxyAuditStatus {
        proxy_process_detected,
        tailscale_dns_ip,
        fake_ip_hijack_detected,
        tun_route_hijack_detected,
        tun_interface_ip,
        recommended_rules_snippet: RECOMMENDED_CLASH_SNIPPET.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_clash_meta_and_split_tun_default_routes_in_en_and_zh() {
        let clean_table = "\
Active Routes:
Network Destination        Netmask          Gateway       Interface  Metric
          0.0.0.0          0.0.0.0     192.168.10.1    192.168.10.20     25
      100.64.2.20  255.255.255.255         On-link      100.64.2.10      5
";
        assert_eq!(parse_route_table_for_proxy_tun(clean_table, true), None);

        let mihomo_tun = "\
活动路由:
网络目标            网络掩码          网关            接口       跃点数
          0.0.0.0          0.0.0.0        在链路上       198.18.0.2      0
          0.0.0.0          0.0.0.0     192.168.10.1    192.168.10.20     25
";
        assert_eq!(
            parse_route_table_for_proxy_tun(mihomo_tun, false),
            Some("198.18.0.2".to_string())
        );

        let split_tun = "\
          0.0.0.0        128.0.0.0         On-link       198.18.0.1      5
        128.0.0.0        128.0.0.0         On-link       198.18.0.1      5
";
        assert_eq!(
            parse_route_table_for_proxy_tun(split_tun, true),
            Some("198.18.0.1".to_string())
        );

        let singbox_tun = "\
          0.0.0.0          0.0.0.0         On-link       172.19.0.1      5
";
        assert_eq!(
            parse_route_table_for_proxy_tun(singbox_tun, true),
            Some("172.19.0.1".to_string())
        );
        // Without a proxy process running, 172.19.0.1 is not flagged
        assert_eq!(parse_route_table_for_proxy_tun(singbox_tun, false), None);
    }
}
