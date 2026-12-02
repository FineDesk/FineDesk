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
}
