use std::ffi::c_void;
use std::net::Ipv4Addr;

use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
use windows::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    GetAdaptersAddresses, GetExtendedUdpTable, IP_ADAPTER_ADDRESSES_LH, MIB_UDP6ROW,
    MIB_UDP6TABLE, MIB_UDPROW, MIB_UDPTABLE, UDP_TABLE_BASIC,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6, SOCKADDR_IN};

const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
const IF_TYPE_TUNNEL: u32 = 131;

/// Returns `true` if `v4` is within RFC1918 private LAN space:
/// `10.0.0.0/8`, `172.16.0.0/12`, or `192.168.0.0/16`.
pub fn is_rfc1918_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

fn is_virtual_adapter_name(friendly: &str, desc: &str) -> bool {
    let combined = format!("{} {}", friendly, desc).to_ascii_lowercase();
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

/// Detect active local LAN IPv4 addresses on this machine using Win32 `GetAdaptersAddresses`.
/// Physical Ethernet/Wi-Fi RFC1918 interfaces are prioritized; Tailscale CGNAT (`100.64.0.0/10`),
/// Clash/Mihomo TUN (`198.18.0.0/15`), link-local (`169.254.0.0/16`), and virtual adapters are excluded.
pub fn detect_local_lan_ipv4s() -> Vec<String> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut buf_len: u32 = 16 * 1024;
    let mut buf = vec![0u8; buf_len as usize];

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
            return Vec::new();
        }
        break;
    }

    let mut physical: Vec<(u8, String)> = Vec::new();
    let mut fallback: Vec<(u8, String)> = Vec::new();

    unsafe {
        let mut ptr = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !ptr.is_null() {
            let adapter = &*ptr;
            // OperStatus 1 = IfOperStatusUp
            let is_up = adapter.OperStatus.0 == 1;
            let is_loopback_or_tunnel =
                adapter.IfType == IF_TYPE_SOFTWARE_LOOPBACK || adapter.IfType == IF_TYPE_TUNNEL;

            if is_up && !is_loopback_or_tunnel {
                let friendly = adapter
                    .FriendlyName
                    .to_string()
                    .unwrap_or_default();
                let desc = adapter
                    .Description
                    .to_string()
                    .unwrap_or_default();
                let is_virt = is_virtual_adapter_name(&friendly, &desc);

                let mut uni = adapter.FirstUnicastAddress;
                while !uni.is_null() {
                    let ua = &*uni;
                    let sa = ua.Address.lpSockaddr;
                    if !sa.is_null() && (*sa).sa_family == AF_INET {
                        let sin = &*(sa as *const SOCKADDR_IN);
                        // S_un.S_addr is stored in network byte order (big-endian bytes in memory)
                        let bytes = sin.sin_addr.S_un.S_addr.to_ne_bytes();
                        let v4 = Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]);
                        if is_rfc1918_v4(v4) {
                            let prio = if bytes[0] == 192 && bytes[1] == 168 {
                                0
                            } else if bytes[0] == 10 {
                                1
                            } else {
                                2
                            };
                            let ip_s = v4.to_string();
                            if is_virt {
                                fallback.push((prio, ip_s));
                            } else {
                                physical.push((prio, ip_s));
                            }
                        }
                    }
                    uni = ua.Next;
                }
            }
            ptr = adapter.Next;
        }
    }

    let mut chosen = if !physical.is_empty() {
        physical
    } else {
        fallback
    };
    chosen.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));

    let mut deduped = Vec::new();
    for (_, ip) in chosen {
        if !deduped.contains(&ip) {
            deduped.push(ip);
        }
    }
    deduped
}

fn check_udp_table_for_port(af: u32, target_port: u16) -> bool {
    let mut size: u32 = 0;
    let first = unsafe {
        GetExtendedUdpTable(None, &mut size, false, af, UDP_TABLE_BASIC, 0)
    };
    if first != ERROR_INSUFFICIENT_BUFFER.0 || size == 0 {
        return false;
    }

    let mut buf = vec![0u8; size as usize + 64];
    let second = unsafe {
        GetExtendedUdpTable(
            Some(buf.as_mut_ptr() as *mut c_void),
            &mut size,
            false,
            af,
            UDP_TABLE_BASIC,
            0,
        )
    };
    if second != ERROR_SUCCESS.0 {
        return false;
    }

    unsafe {
        if af == AF_INET.0 as u32 {
            if buf.len() < std::mem::size_of::<MIB_UDPTABLE>() {
                return false;
            }
            let table = &*(buf.as_ptr() as *const MIB_UDPTABLE);
            let count = table.dwNumEntries as usize;
            let rows_ptr = table.table.as_ptr() as *const MIB_UDPROW;
            let max_fit = (buf.len().saturating_sub(std::mem::size_of::<u32>()))
                / std::mem::size_of::<MIB_UDPROW>();
            let safe_count = count.min(max_fit);
            for i in 0..safe_count {
                let row = &*rows_ptr.add(i);
                let local_port = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
                if local_port == target_port {
                    return true;
                }
            }
        } else if af == AF_INET6.0 as u32 {
            if buf.len() < std::mem::size_of::<MIB_UDP6TABLE>() {
                return false;
            }
            let table = &*(buf.as_ptr() as *const MIB_UDP6TABLE);
            let count = table.dwNumEntries as usize;
            let rows_ptr = table.table.as_ptr() as *const MIB_UDP6ROW;
            let max_fit = (buf.len().saturating_sub(std::mem::size_of::<u32>()))
                / std::mem::size_of::<MIB_UDP6ROW>();
            let safe_count = count.min(max_fit);
            for i in 0..safe_count {
                let row = &*rows_ptr.add(i);
                let local_port = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
                if local_port == target_port {
                    return true;
                }
            }
        }
    }
    false
}

/// Read-only Win32 check whether any local process currently holds an active UDP socket on `port`
/// (checks both IPv4 and IPv6 tables; never attempts to bind or touch the port).
pub fn is_local_udp_port_bound(port: u16) -> bool {
    check_udp_table_for_port(AF_INET.0 as u32, port)
        || check_udp_table_for_port(AF_INET6.0 as u32, port)
}

/// Verified against official Sunshine `src/stream.cpp`: Sunshine binds UDP `47998` (VIDEO_STREAM_PORT)
/// and `47999` (CONTROL_PORT) ONLY while a remote Moonlight client is actively streaming,
/// and immediately releases them upon `CLIENT DISCONNECTED`.
pub fn is_sunshine_udp_stream_active() -> bool {
    is_local_udp_port_bound(47998) || is_local_udp_port_bound(47999)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_rfc1918_and_excludes_public_and_tailscale() {
        assert!(is_rfc1918_v4(Ipv4Addr::new(192, 168, 1, 25)));
        assert!(is_rfc1918_v4(Ipv4Addr::new(10, 0, 12, 8)));
        assert!(is_rfc1918_v4(Ipv4Addr::new(172, 16, 0, 1)));
        assert!(is_rfc1918_v4(Ipv4Addr::new(172, 31, 255, 254)));

        assert!(!is_rfc1918_v4(Ipv4Addr::new(100, 68, 249, 16)));
        assert!(!is_rfc1918_v4(Ipv4Addr::new(198, 18, 0, 1)));
        assert!(!is_rfc1918_v4(Ipv4Addr::new(169, 254, 1, 2)));
        assert!(!is_rfc1918_v4(Ipv4Addr::new(172, 15, 0, 1)));
        assert!(!is_rfc1918_v4(Ipv4Addr::new(172, 32, 0, 1)));
        assert!(!is_rfc1918_v4(Ipv4Addr::new(8, 8, 8, 8)));
    }

    #[test]
    fn filters_virtual_adapter_markers() {
        assert!(is_virtual_adapter_name("vEthernet (WSL)", "Hyper-V Virtual Ethernet"));
        assert!(is_virtual_adapter_name("Tailscale", "Tailscale Tunnel"));
        assert!(is_virtual_adapter_name("Mihomo", "Wintun Userspace Tunnel"));
        assert!(!is_virtual_adapter_name("以太网", "Realtek PCIe 2.5GbE Family Controller"));
        assert!(!is_virtual_adapter_name("WLAN", "Intel(R) Wi-Fi 6E AX211 160MHz"));
    }

    #[test]
    fn detects_bound_ephemeral_udp_port() {
        let sock = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind ephemeral udp");
        let port = sock.local_addr().unwrap().port();
        assert!(is_local_udp_port_bound(port));
        drop(sock);
        assert!(!is_local_udp_port_bound(port));
    }
}
