use std::process::Command;

use serde_json::Value;

use crate::model::{TailscalePeerSummary, TailscaleStatus};

/// Parse `tailscale status --json` output into strongly-typed status summary.
pub fn parse_tailscale_status_json(raw: &str) -> Result<TailscaleStatus, String> {
    let v: Value = serde_json::from_str(raw).map_err(|e| format!("Invalid tailscale JSON: {e}"))?;
    let backend_state = v
        .get("BackendState")
        .and_then(Value::as_str)
        .unwrap_or("Unknown")
        .to_string();

    let self_node = v.get("Self");
    let self_ipv4 = self_node
        .and_then(|s| s.get("TailscaleIPs"))
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .find(|ip| ip.contains('.'))
                .map(ToString::to_string)
        });
    let self_hostname = self_node
        .and_then(|s| s.get("HostName"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let key_expiry = self_node
        .and_then(|s| s.get("KeyExpiry"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !s.starts_with("0001-01-01"))
        .map(ToString::to_string);

    let mut peers = Vec::new();
    if let Some(peer_map) = v.get("Peer").and_then(Value::as_object) {
        for peer in peer_map.values() {
            let host_name = peer
                .get("HostName")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            let dns_name = peer
                .get("DNSName")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim_end_matches('.')
                .to_string();
            let ipv4 = peer
                .get("TailscaleIPs")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .find(|ip| ip.contains('.'))
                        .map(ToString::to_string)
                });
            let online = peer.get("Online").and_then(Value::as_bool).unwrap_or(false);
            let cur_addr = peer
                .get("CurAddr")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let relay_code = peer
                .get("Relay")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let peer_key_expiry = peer
                .get("KeyExpiry")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty() && !s.starts_with("0001-01-01"))
                .map(ToString::to_string);

            let connection_kind = if !online {
                "offline"
            } else if !cur_addr.is_empty() {
                "direct_p2p"
            } else if relay_code.is_some() {
                "derp_relay"
            } else {
                "unknown"
            }
            .to_string();

            peers.push(TailscalePeerSummary {
                host_name,
                dns_name,
                ipv4,
                online,
                connection_kind,
                relay_code,
                key_expiry: peer_key_expiry,
            });
        }
    }

    peers.sort_by(|a, b| b.online.cmp(&a.online).then(a.host_name.cmp(&b.host_name)));

    Ok(TailscaleStatus {
        installed: true,
        backend_state,
        self_ipv4,
        self_hostname,
        key_expiry,
        peers,
    })
}

/// Locate local `tailscale.exe` CLI if installed on PATH or standard Windows install folder.
pub fn find_tailscale_cli_bin() -> Option<&'static str> {
    let candidates = [
        "tailscale",
        r"C:\Program Files\Tailscale\tailscale.exe",
        r"C:\Program Files (x86)\Tailscale\tailscale.exe",
    ];
    for bin in candidates {
        let mut cmd = Command::new(bin);
        cmd.arg("version");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if cmd.output().is_ok() {
            return Some(bin);
        }
    }
    None
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TailscaleResumeOutcome {
    pub attempted: bool,
    pub resumed: bool,
    pub unattended_applied: bool,
    pub needs_login: bool,
    pub detail: String,
    pub status: TailscaleStatus,
}

/// Returns true only when Tailscale is installed & already authenticated previously,
/// yet currently idle/stopped after reboot (e.g. `tailscale-ipn.exe` hidden without `--unattended`).
pub fn should_attempt_tailscale_resume(status: &TailscaleStatus) -> bool {
    if !status.installed {
        return false;
    }
    matches!(
        status.backend_state.as_str(),
        "Stopped" | "NoState" | "Starting" | "StoppedOrNeedsLogin"
    )
}

/// Ensure Windows Tailscale runs in `Unattended Mode` (`ForceDaemon = true`) so reboots never
/// disconnect when `tailscale-ipn.exe` tray is hidden, and automatically wake a `Stopped`/`NoState`
/// node back into `Running` with zero UAC and zero browser popup.
pub fn ensure_tailscale_unattended_and_resume() -> TailscaleResumeOutcome {
    let initial = query_local_tailscale();
    if !initial.installed {
        return TailscaleResumeOutcome {
            attempted: false,
            resumed: false,
            unattended_applied: false,
            needs_login: false,
            detail: "本机未安装跨网组件".into(),
            status: initial,
        };
    }

    if matches!(
        initial.backend_state.as_str(),
        "NeedsLogin" | "NeedsMachineAuth"
    ) {
        return TailscaleResumeOutcome {
            attempted: false,
            resumed: false,
            unattended_applied: false,
            needs_login: true,
            detail: "跨网私网尚未登录，请通过 8 位专属连接码或密钥一键入网".into(),
            status: initial,
        };
    }

    let Some(bin) = find_tailscale_cli_bin() else {
        return TailscaleResumeOutcome {
            attempted: false,
            resumed: false,
            unattended_applied: false,
            needs_login: false,
            detail: "未找到 tailscale CLI".into(),
            status: initial,
        };
    };

    let run_ts = |args: &[&str]| -> (bool, String) {
        let mut cmd = Command::new(bin);
        cmd.args(args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        match cmd.output() {
            Ok(o) => {
                let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&o.stdout).trim().to_string();
                let msg = if !stderr.is_empty() { stderr } else { stdout };
                (o.status.success(), msg)
            }
            Err(e) => (false, e.to_string()),
        }
    };

    if initial.backend_state == "Running" {
        let (unattended_applied, _) = run_ts(&["set", "--unattended"]);
        return TailscaleResumeOutcome {
            attempted: false,
            resumed: false,
            unattended_applied,
            needs_login: false,
            detail: if unattended_applied {
                "跨网私网在线，已锁定开机无人值守自连模式".into()
            } else {
                "跨网私网在线".into()
            },
            status: initial,
        };
    }

    if !should_attempt_tailscale_resume(&initial) {
        return TailscaleResumeOutcome {
            attempted: false,
            resumed: false,
            unattended_applied: false,
            needs_login: false,
            detail: format!("当前跨网状态: {}", initial.backend_state),
            status: initial,
        };
    }

    // Tailscale was installed & logged in previously, but stopped after reboot (missing ForceDaemon).
    let (unattended_applied, set_msg) = run_ts(&["set", "--unattended"]);
    let (_, up_msg) = run_ts(&["up", "--unattended", "--timeout=12s"]);
    let after = query_local_tailscale();
    let resumed = after.installed && after.backend_state == "Running";
    let needs_login = matches!(
        after.backend_state.as_str(),
        "NeedsLogin" | "NeedsMachineAuth"
    );
    let reason = if !up_msg.is_empty() {
        up_msg
    } else {
        set_msg
    };
    let short_reason = reason.lines().next().unwrap_or("").trim();
    let detail = if resumed {
        "已自动恢复跨外网私网并启用开机无人值守自连".into()
    } else if needs_login {
        "跨网登录凭据已失效，请重新粘贴主机专属码或 8 位码入网".into()
    } else if !short_reason.is_empty() {
        format!(
            "尝试唤醒跨网私网未就绪（{}：{}）",
            after.backend_state, short_reason
        )
    } else {
        format!("尝试唤醒跨网私网未就绪（当前状态：{}）", after.backend_state)
    };

    TailscaleResumeOutcome {
        attempted: true,
        resumed,
        unattended_applied,
        needs_login,
        detail,
        status: after,
    }
}

/// Probe local Tailscale CLI if installed on PATH or standard Windows install folder.
pub fn query_local_tailscale() -> TailscaleStatus {
    let candidates = [
        "tailscale",
        r"C:\Program Files\Tailscale\tailscale.exe",
        r"C:\Program Files (x86)\Tailscale\tailscale.exe",
    ];

    for bin in candidates {
        let mut cmd = Command::new(bin);
        cmd.args(["status", "--json"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        if let Ok(output) = cmd.output() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if let Ok(parsed) = parse_tailscale_status_json(&stdout) {
                return parsed;
            }
            return TailscaleStatus {
                installed: true,
                backend_state: if output.status.success() {
                    "ParseError".into()
                } else {
                    "StoppedOrNeedsLogin".into()
                },
                self_ipv4: None,
                self_hostname: None,
                key_expiry: None,
                peers: vec![],
            };
        }
    }

    TailscaleStatus {
        installed: false,
        backend_state: "NotInstalled".into(),
        self_ipv4: None,
        self_hostname: None,
        key_expiry: None,
        peers: vec![],
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TailscalePingResult {
    pub reachable: bool,
    pub connection_kind: String, // "direct_p2p" | "derp_relay" | "unreachable"
    pub latency_ms: Option<u32>,
    pub detail: String,
}

/// Parse single-line `tailscale ping` output, e.g.:
/// `pong from office-pc (100.68.249.16) via 116.25.10.8:41641 in 11ms`
/// or `pong from office-pc (100.68.249.16) via DERP(hkg) in 38.4ms`
pub fn parse_tailscale_ping_output(stdout: &str) -> TailscalePingResult {
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("pong from ") {
            continue;
        }
        let connection_kind = if trimmed.contains(" via DERP(") {
            "derp_relay"
        } else if trimmed.contains(" via ") {
            "direct_p2p"
        } else {
            "unknown"
        }
        .to_string();

        let latency_ms = trimmed.rsplit(" in ").next().and_then(|dur| {
            let s = dur.trim();
            if let Some(ms_str) = s.strip_suffix("ms") {
                ms_str.parse::<f64>().ok().map(|v| v.round().max(1.0) as u32)
            } else if let Some(us_str) = s.strip_suffix("µs").or_else(|| s.strip_suffix("us")) {
                us_str.parse::<f64>().ok().map(|_| 1u32)
            } else if let Some(sec_str) = s.strip_suffix('s') {
                sec_str.parse::<f64>().ok().map(|v| (v * 1000.0).round() as u32)
            } else {
                None
            }
        });

        return TailscalePingResult {
            reachable: true,
            connection_kind,
            latency_ms,
            detail: trimmed.to_string(),
        };
    }

    TailscalePingResult {
        reachable: false,
        connection_kind: "unreachable".into(),
        latency_ms: None,
        detail: stdout.trim().to_string(),
    }
}

/// Probe peer latency:
/// - For RFC1918 private LAN / loopback targets: measures direct TCP RTT against FineDesk (47995)
///   or Sunshine (47989/47984) ports and returns `connection_kind = "lan_direct"`.
/// - For Tailscale CGNAT (`100.64.0.0/10`) or hostnames: runs `tailscale ping -c 1 --timeout=3s`.
pub fn ping_tailscale_peer(target_ip: &str) -> TailscalePingResult {
    let clean = target_ip.trim();
    if clean.is_empty() {
        return TailscalePingResult {
            reachable: false,
            connection_kind: "unreachable".into(),
            latency_ms: None,
            detail: "Empty target IP".into(),
        };
    }

    if let Ok(ip) = clean.parse::<std::net::Ipv4Addr>() {
        let o = ip.octets();
        let is_lan_or_loopback = ip.is_loopback()
            || o[0] == 10
            || (o[0] == 172 && (16..=31).contains(&o[1]))
            || (o[0] == 192 && o[1] == 168);
        if is_lan_or_loopback {
            return ping_lan_direct_ipv4(ip);
        }
    }

    let candidates = [
        "tailscale",
        r"C:\Program Files\Tailscale\tailscale.exe",
        r"C:\Program Files (x86)\Tailscale\tailscale.exe",
    ];
    for bin in candidates {
        let mut cmd = Command::new(bin);
        cmd.args(["ping", "-c", "1", "--timeout=3s", clean]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        if let Ok(output) = cmd.output() {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return parse_tailscale_ping_output(&combined);
        }
    }

    TailscalePingResult {
        reachable: false,
        connection_kind: "unreachable".into(),
        latency_ms: None,
        detail: "Tailscale CLI not found".into(),
    }
}

fn ping_lan_direct_ipv4(ip: std::net::Ipv4Addr) -> TailscalePingResult {
    use std::net::{SocketAddr, TcpStream};
    use std::time::{Duration, Instant};

    for port in [47995u16, 47989, 47984] {
        let addr = SocketAddr::from((ip, port));
        let start = Instant::now();
        if TcpStream::connect_timeout(&addr, Duration::from_millis(800)).is_ok() {
            let rtt = start.elapsed().as_millis().max(1) as u32;
            return TailscalePingResult {
                reachable: true,
                connection_kind: "lan_direct".into(),
                latency_ms: Some(rtt),
                detail: format!("LAN direct TCP {ip}:{port} in {rtt}ms"),
            };
        }
    }

    // Fallback to single ICMP echo so user knows whether the PC is online even if service ports are closed
    let mut cmd = Command::new("ping");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.args(["-n", "1", "-w", "900", &ip.to_string()])
            .creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        cmd.args(["-c", "1", "-W", "1", &ip.to_string()]);
    }

    let start = Instant::now();
    if let Ok(out) = cmd.output() {
        if out.status.success() {
            let rtt = start.elapsed().as_millis().max(1) as u32;
            return TailscalePingResult {
                reachable: true,
                connection_kind: "lan_direct".into(),
                latency_ms: Some(rtt.min(999)),
                detail: format!("LAN ICMP reachable ({ip}) - service ports not open yet"),
            };
        }
    }

    TailscalePingResult {
        reachable: false,
        connection_kind: "unreachable".into(),
        latency_ms: None,
        detail: format!("LAN host {ip} unreachable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_direct_p2p_and_derp_relay_peers() {
        let sample = r#"{
            "BackendState": "Running",
            "Self": {
                "HostName": "my-laptop",
                "TailscaleIPs": ["100.77.1.2", "fd7a:115c::2"],
                "KeyExpiry": "0001-01-01T00:00:00Z"
            },
            "Peer": {
                "nodekey:1": {
                    "HostName": "office-rtx5060ti",
                    "DNSName": "office-rtx5060ti.tail123.ts.net.",
                    "TailscaleIPs": ["100.77.1.10"],
                    "Online": true,
                    "CurAddr": "116.25.10.8:41641",
                    "Relay": "hkg"
                },
                "nodekey:2": {
                    "HostName": "relay-node",
                    "DNSName": "relay-node.tail123.ts.net.",
                    "TailscaleIPs": ["100.77.1.11"],
                    "Online": true,
                    "CurAddr": "",
                    "Relay": "sin"
                }
            }
        }"#;

        let status = parse_tailscale_status_json(sample).unwrap();
        assert_eq!(status.backend_state, "Running");
        assert_eq!(status.self_ipv4.as_deref(), Some("100.77.1.2"));
        assert_eq!(status.key_expiry, None);
        assert_eq!(status.peers.len(), 2);
        let office = status
            .peers
            .iter()
            .find(|p| p.host_name == "office-rtx5060ti")
            .unwrap();
        assert_eq!(office.connection_kind, "direct_p2p");
        let relay = status
            .peers
            .iter()
            .find(|p| p.host_name == "relay-node")
            .unwrap();
        assert_eq!(relay.connection_kind, "derp_relay");
    }

    #[test]
    fn parses_direct_and_derp_ping_latency() {
        let p2p = parse_tailscale_ping_output(
            "pong from office-pc (100.68.249.16) via 116.25.10.8:41641 in 11.4ms\n",
        );
        assert!(p2p.reachable);
        assert_eq!(p2p.connection_kind, "direct_p2p");
        assert_eq!(p2p.latency_ms, Some(11));

        let derp = parse_tailscale_ping_output(
            "pong from office-pc (100.68.249.16) via DERP(hkg) in 42ms\n",
        );
        assert!(derp.reachable);
        assert_eq!(derp.connection_kind, "derp_relay");
        assert_eq!(derp.latency_ms, Some(42));
    }

    #[test]
    fn gates_tailscale_auto_resume_states_safely() {
        let mk = |installed: bool, state: &str| TailscaleStatus {
            installed,
            backend_state: state.into(),
            self_ipv4: None,
            self_hostname: None,
            key_expiry: None,
            peers: vec![],
        };
        assert!(should_attempt_tailscale_resume(&mk(true, "Stopped")));
        assert!(should_attempt_tailscale_resume(&mk(true, "NoState")));
        assert!(should_attempt_tailscale_resume(&mk(true, "StoppedOrNeedsLogin")));
        assert!(!should_attempt_tailscale_resume(&mk(true, "NeedsLogin")));
        assert!(!should_attempt_tailscale_resume(&mk(true, "Running")));
        assert!(!should_attempt_tailscale_resume(&mk(false, "NotInstalled")));
    }
}
