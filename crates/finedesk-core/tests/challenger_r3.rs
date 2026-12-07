use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket as TokioUdpSocket};

use finedesk_core::engines::chat::IncomingChatMessage;
use finedesk_core::engines::diagnostics::{sanitize_json_text, sanitize_key_value_text};
use finedesk_core::engines::file_transfer::IncomingFileReceived;
use finedesk_core::engines::pairing_bridge::{
    HostPairingConfig, IncomingPairApproval, PairingBridgeState, WolDirectRelayRequest,
    decode_base64url, encode_base64url, run_pairing_bridge_listener_with_shutdown,
    send_direct_wol_relay_on_port, unix_now_secs,
};
use finedesk_core::engines::relay::MAX_RELAY_ENVELOPE_BYTES;
use finedesk_core::engines::wol::{
    WolChannelRole, WolChannelSecretEntry, WolRelayCommand, WolReplayCache, WolSendStatus,
    WolStepStatus, build_magic_packet, compute_directed_broadcast, decrypt_wol_command,
    derive_wol_master_key, derive_wol_slot_id, encrypt_wol_command, evaluate_wol_readiness,
    format_mac_address, ip_in_cidr, normalize_mac_address, parse_mac_address,
    poll_and_process_wol_channel, prefix_len_to_netmask, send_wol_via_relay,
    validate_command_freshness, verify_and_decrypt_direct_wol_envelope, wake_lan_direct,
};
use finedesk_core::platform::{WolAdapterSnapshot, WolHostProbeSnapshot};

#[test]
fn mac_address_adversarial_formats_and_special_addresses() {
    // Valid mixed-case, dash, Cisco dot, and bare 12-hex formats
    assert_eq!(
        normalize_mac_address("aA:bB:cC:dD:eE:fF").unwrap(),
        "AA:BB:CC:DD:EE:FF"
    );
    assert_eq!(
        normalize_mac_address("  02-00-00-1a-2b-3c  ").unwrap(),
        "02:00:00:1A:2B:3C"
    );
    assert_eq!(
        normalize_mac_address("0200.00ab.cdef").unwrap(),
        "02:00:00:AB:CD:EF"
    );
    assert_eq!(
        normalize_mac_address("020000abcdef").unwrap(),
        "02:00:00:AB:CD:EF"
    );

    // Zero MAC and Broadcast MAC rejected across all notations
    for bad in [
        "00:00:00:00:00:00",
        "00-00-00-00-00-00",
        "0000.0000.0000",
        "000000000000",
        "FF:FF:FF:FF:FF:FF",
        "ff-ff-ff-ff-ff-ff",
        "ffff.ffff.ffff",
        "ffffffffffff",
    ] {
        assert!(parse_mac_address(bad).is_err(), "expected rejection for {bad}");
    }

    // Malformed syntax, wrong lengths, non-hex, unicode lookalikes
    for malformed in [
        "",
        "   ",
        "02:00:00:11:22",
        "02:00:00:11:22:33:44",
        "0200.0011.22",
        "02000011223",
        "0200001122334",
        "GG:00:00:11:22:33",
        "02:00:00:11:22:3Z",
        "02::00:11:22:33",
        "02:0:00:11:22:33",
        "ＡＡ:BB:CC:DD:EE:FF",
    ] {
        assert!(
            parse_mac_address(malformed).is_err(),
            "expected rejection for malformed MAC {malformed:?}"
        );
    }
}

#[test]
fn subnet_calculation_boundary_and_invalid_masks() {
    assert_eq!(prefix_len_to_netmask(32).unwrap(), Ipv4Addr::new(255, 255, 255, 255));
    assert_eq!(prefix_len_to_netmask(31).unwrap(), Ipv4Addr::new(255, 255, 255, 254));
    assert_eq!(prefix_len_to_netmask(24).unwrap(), Ipv4Addr::new(255, 255, 255, 0));
    assert_eq!(prefix_len_to_netmask(16).unwrap(), Ipv4Addr::new(255, 255, 0, 0));
    assert_eq!(prefix_len_to_netmask(0).unwrap(), Ipv4Addr::new(0, 0, 0, 0));
    assert!(prefix_len_to_netmask(33).is_err());

    assert_eq!(
        compute_directed_broadcast(Ipv4Addr::new(192, 168, 10, 42), "/32").unwrap(),
        Ipv4Addr::new(192, 168, 10, 42)
    );
    assert_eq!(
        compute_directed_broadcast(Ipv4Addr::new(192, 168, 10, 42), "255.255.255.255").unwrap(),
        Ipv4Addr::new(192, 168, 10, 42)
    );
    assert_eq!(
        compute_directed_broadcast(Ipv4Addr::new(192, 168, 10, 42), "/31").unwrap(),
        Ipv4Addr::new(192, 168, 10, 43)
    );
    assert_eq!(
        compute_directed_broadcast(Ipv4Addr::new(192, 168, 10, 42), "24").unwrap(),
        Ipv4Addr::new(192, 168, 10, 255)
    );
    assert_eq!(
        compute_directed_broadcast(Ipv4Addr::new(172, 16, 45, 67), "/16").unwrap(),
        Ipv4Addr::new(172, 16, 255, 255)
    );

    for bad_mask in [
        "",
        "   ",
        "/33",
        "33",
        "999",
        "255.0.255.0",
        "0.255.255.255",
        "255.255.255.1",
        "not-a-mask",
    ] {
        assert!(
            compute_directed_broadcast(Ipv4Addr::new(192, 168, 1, 10), bad_mask).is_err(),
            "expected invalid subnet mask rejection for {bad_mask:?}"
        );
    }

    assert!(ip_in_cidr(Ipv4Addr::new(192, 168, 1, 1), "192.168.1.0/255.255.255.0").unwrap());
    assert!(ip_in_cidr(Ipv4Addr::new(192, 168, 1, 1), "192.168.1.1/32").unwrap());
    assert!(!ip_in_cidr(Ipv4Addr::new(192, 168, 1, 2), "192.168.1.1/32").unwrap());
    for bad_cidr in [
        "192.168.1.0",
        "192.168.1.0/",
        "192.168.1.0/33",
        "192.168.1.0/24/extra",
        "999.168.1.0/24",
        "192.168.1.0/255.0.255.0",
    ] {
        assert!(
            ip_in_cidr(Ipv4Addr::new(192, 168, 1, 1), bad_cidr).is_err(),
            "expected invalid CIDR rejection for {bad_cidr:?}"
        );
    }
}

#[test]
fn magic_packet_exact_102_byte_layout() {
    let mac = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
    let pkt = build_magic_packet(&mac);
    assert_eq!(pkt.len(), 102);
    assert_eq!(&pkt[0..6], &[0xFF; 6]);
    for rep in 0..16 {
        let offset = 6 + rep * 6;
        assert_eq!(&pkt[offset..offset + 6], &mac);
    }
}

#[test]
fn per_target_slot_uniqueness_zero_leakage_and_aead_tamper_rejection() {
    let secret = "synthetic-wol-secret-challenger-2026";
    let mac_a = parse_mac_address("02:00:00:11:22:33").unwrap();
    let mac_b = parse_mac_address("02:00:00:11:22:34").unwrap();
    let master = derive_wol_master_key(secret).unwrap();
    let slot_a = derive_wol_slot_id(&master, &mac_a);
    let slot_b = derive_wol_slot_id(&master, &mac_b);

    assert_eq!(slot_a.len(), 64);
    assert_eq!(slot_b.len(), 64);
    assert!(slot_a.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    assert_ne!(slot_a, slot_b, "different target MACs must yield distinct slots");

    let cmd = WolRelayCommand {
        v: 1,
        request_id: "req-challenger-01".into(),
        target_mac: "02-00-00-11-22-33".into(),
        target_name: "Lab-Host-Alpha".into(),
        broadcast_ip: Some("192.0.2.255".into()),
        port: 9,
        issued_at_unix: 1_700_000_000,
        sender_name: "Challenger-Ctrl".into(),
    };

    let (slot_id, env) = encrypt_wol_command(secret, &cmd, 120).unwrap();
    assert_eq!(slot_id, slot_a);

    let wire = serde_json::to_string(&env).unwrap();
    assert!(wire.len() <= MAX_RELAY_ENVELOPE_BYTES);
    for sensitive in [
        "02:00:00:11:22:33",
        "02-00-00-11-22-33",
        "192.0.2.255",
        "Lab-Host-Alpha",
        "Challenger-Ctrl",
        "req-challenger-01",
        secret,
    ] {
        assert!(!wire.contains(sensitive), "wire envelope leaked {sensitive}");
    }

    // Valid decrypt normalizes MAC
    let dec = decrypt_wol_command(secret, &mac_a, &slot_id, &env).unwrap();
    assert_eq!(dec.target_mac, format_mac_address(&mac_a));

    // Wrong secret / wrong MAC / wrong AAD slot rejected
    assert!(decrypt_wol_command("wrong-secret", &mac_a, &slot_id, &env).is_err());
    assert!(decrypt_wol_command(secret, &mac_b, &slot_id, &env).is_err());
    assert!(decrypt_wol_command(secret, &mac_b, &slot_b, &env).is_err());

    // Tampered AEAD ciphertext/tag
    let mut bad_ct = env.clone();
    let mut ct_bytes = decode_base64url(&bad_ct.ct).unwrap();
    let last_idx = ct_bytes.len() - 1;
    ct_bytes[last_idx] ^= 0x01; // flip bit in GCM auth tag
    bad_ct.ct = encode_base64url(&ct_bytes);
    assert!(decrypt_wol_command(secret, &mac_a, &slot_id, &bad_ct).is_err());

    // Tampered nonce
    let mut bad_nonce = env.clone();
    let mut nonce_bytes = decode_base64url(&bad_nonce.nonce).unwrap();
    nonce_bytes[0] ^= 0x80;
    bad_nonce.nonce = encode_base64url(&nonce_bytes);
    assert!(decrypt_wol_command(secret, &mac_a, &slot_id, &bad_nonce).is_err());

    // Tampered salt
    let mut bad_salt = env.clone();
    let mut salt_bytes = decode_base64url(&bad_salt.salt).unwrap();
    salt_bytes[0] ^= 0x80;
    bad_salt.salt = encode_base64url(&salt_bytes);
    assert!(decrypt_wol_command(secret, &mac_a, &slot_id, &bad_salt).is_err());

    // Wrong version
    let mut bad_ver = env;
    bad_ver.v = 99;
    assert!(decrypt_wol_command(secret, &mac_a, &slot_id, &bad_ver).is_err());
}

#[test]
fn clock_skew_boundaries_and_replay_cache() {
    let now = 1_700_000_000u64;
    assert!(validate_command_freshness(now + 10, now).is_ok());
    assert!(validate_command_freshness(now + 300, now).is_ok());
    assert!(validate_command_freshness(now - 300, now).is_ok());
    assert!(validate_command_freshness(now + 301, now).is_err());
    assert!(validate_command_freshness(now - 301, now).is_err());
    // Extreme u64 boundaries without underflow/overflow panic
    assert!(validate_command_freshness(u64::MAX, 0).is_err());
    assert!(validate_command_freshness(0, now).is_err());

    let mut cache = WolReplayCache::new(2);
    assert!(!cache.check_and_insert(""));
    assert!(!cache.check_and_insert("   "));
    assert!(cache.check_and_insert("id-1"));
    assert!(!cache.check_and_insert("id-1"));
    assert!(cache.check_and_insert("id-2"));
    assert!(cache.check_and_insert("id-3"));
    assert_eq!(cache.len(), 2);
    assert!(cache.check_and_insert("id-1"));
}

#[tokio::test]
async fn relay_409_controller_only_and_stale_skew_rejection_e2e() {
    let store: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let get_count: Arc<Mutex<u32>> = Arc::new(Mutex::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_port = listener.local_addr().unwrap().port();
    let store_bg = store.clone();
    let get_bg = get_count.clone();

    let srv = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let st = store_bg.clone();
            let gc = get_bg.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("");
                let body = req.split("\r\n\r\n").nth(1).unwrap_or("").to_string();

                let (status, resp_body) = if let Some(slot) = path.strip_prefix("/v1/mailbox/") {
                    match method {
                        "PUT" => {
                            let mut g = st.lock().unwrap();
                            if g.contains_key(slot) {
                                ("409 Conflict", r#"{"error":"slot_exists"}"#.to_string())
                            } else {
                                g.insert(slot.to_string(), body);
                                ("201 Created", r#"{"ok":true,"expires_in":120}"#.to_string())
                            }
                        }
                        "GET" => {
                            *gc.lock().unwrap() += 1;
                            let mut g = st.lock().unwrap();
                            match g.remove(slot) {
                                Some(val) => ("200 OK", val),
                                None => ("404 Not Found", r#"{"error":"not_found"}"#.to_string()),
                            }
                        }
                        _ => ("405 Method Not Allowed", String::new()),
                    }
                } else {
                    ("404 Not Found", String::new())
                };

                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let base_url = format!("http://127.0.0.1:{relay_port}");
    let secret = "challenger-relay-secret-v1";
    let target_mac = "02:00:00:55:66:77";
    let helper_own_mac = "02:00:00:88:99:AA";

    let udp_rx = TokioUdpSocket::bind("127.0.0.1:0").await.unwrap();
    let udp_port = udp_rx.local_addr().unwrap().port();
    let now = unix_now_secs();

    // 1. Stale command (>300s future skew) queued then rejected by helper
    let stale_cmd = WolRelayCommand {
        v: 1,
        request_id: "stale-skew-301".into(),
        target_mac: target_mac.into(),
        target_name: "Node-A".into(),
        broadcast_ip: Some("127.0.0.1".into()),
        port: udp_port,
        issued_at_unix: now + 301,
        sender_name: "Ctrl".into(),
    };
    let queued = send_wol_via_relay(&base_url, secret, &stale_cmd)
        .await
        .unwrap();
    assert_eq!(queued.status, WolSendStatus::RelayQueued);

    // 409 Conflict -> AlreadyQueued
    let queued_dup = send_wol_via_relay(&base_url, secret, &stale_cmd)
        .await
        .unwrap();
    assert_eq!(queued_dup.status, WolSendStatus::AlreadyQueued);

    // ControllerOnly NEVER polls
    let mut replay_cache = WolReplayCache::new(64);
    let ctrl_only = WolChannelSecretEntry {
        channel_id: "ch-c".into(),
        label: "Ctrl".into(),
        secret_dpapi: secret.into(),
        relay_url: Some(base_url.clone()),
        role: WolChannelRole::ControllerOnly,
        lan_subnet_cidr: None,
        helper_target_macs: vec![target_mac.into()],
    };
    let _ = poll_and_process_wol_channel(
        &ctrl_only,
        &base_url,
        &[],
        &[Ipv4Addr::LOCALHOST],
        &mut replay_cache,
        now,
    )
    .await;
    assert_eq!(*get_count.lock().unwrap(), 0, "ControllerOnly must never GET");

    // Helper with mismatched lan_subnet_cidr skips polling
    let wrong_lan_helper = WolChannelSecretEntry {
        channel_id: "ch-h".into(),
        label: "Helper".into(),
        secret_dpapi: secret.into(),
        relay_url: Some(base_url.clone()),
        role: WolChannelRole::HelperAndController,
        lan_subnet_cidr: Some("192.0.2.0/24".into()),
        helper_target_macs: vec![helper_own_mac.into(), target_mac.into()],
    };
    let _ = poll_and_process_wol_channel(
        &wrong_lan_helper,
        &base_url,
        &[helper_own_mac.into()],
        &[Ipv4Addr::LOCALHOST],
        &mut replay_cache,
        now,
    )
    .await;
    assert_eq!(*get_count.lock().unwrap(), 0);

    // Matching subnet helper polls and rejects >300s skew without emitting UDP
    let mut good_helper = wrong_lan_helper;
    good_helper.lan_subnet_cidr = Some("127.0.0.0/8".into());
    let stale_poll = poll_and_process_wol_channel(
        &good_helper,
        &base_url,
        &[helper_own_mac.into()],
        &[Ipv4Addr::LOCALHOST],
        &mut replay_cache,
        now,
    )
    .await;
    assert!(stale_poll.woken_targets.is_empty());
    assert!(!stale_poll.errors.is_empty());
    assert!(
        tokio::time::timeout(Duration::from_millis(120), udp_rx.recv_from(&mut [0u8; 128]))
            .await
            .is_err(),
        "stale command must not emit UDP Magic Packet"
    );

    // 2. Slight forward clock skew (+10s) succeeds
    let valid_cmd = WolRelayCommand {
        v: 1,
        request_id: "valid-skew-10".into(),
        target_mac: target_mac.into(),
        target_name: "Node-A".into(),
        broadcast_ip: Some("127.0.0.1".into()),
        port: udp_port,
        issued_at_unix: now + 10,
        sender_name: "Ctrl".into(),
    };
    assert_eq!(
        send_wol_via_relay(&base_url, secret, &valid_cmd)
            .await
            .unwrap()
            .status,
        WolSendStatus::RelayQueued
    );
    let ok_poll = poll_and_process_wol_channel(
        &good_helper,
        &base_url,
        &[helper_own_mac.into()],
        &[Ipv4Addr::LOCALHOST],
        &mut replay_cache,
        now,
    )
    .await;
    assert_eq!(ok_poll.woken_targets.len(), 1);
    let mut rx_buf = [0u8; 256];
    let (n, _) = tokio::time::timeout(Duration::from_secs(2), udp_rx.recv_from(&mut rx_buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n, 102);
    assert_eq!(
        &rx_buf[..n],
        &build_magic_packet(&parse_mac_address(target_mac).unwrap())
    );

    srv.abort();
}

#[tokio::test]
async fn direct_wol_relay_rejects_temp_invite_bad_envelope_controller_only_and_rate_limits() {
    let mut cfg = HostPairingConfig::default();
    cfg.access_password = "445566".into();
    let state = Arc::new(PairingBridgeState::new("helper-node".into(), cfg));

    let secret = "direct-relay-challenger-secret";
    let target_mac = "02:00:00:AB:CD:EF";
    let ctrl_only_secret = "controller-only-secret";

    state.set_wol_channels(vec![
        WolChannelSecretEntry {
            channel_id: "ctrl-only".into(),
            label: "CtrlOnly".into(),
            secret_dpapi: ctrl_only_secret.into(),
            relay_url: None,
            role: WolChannelRole::ControllerOnly,
            lan_subnet_cidr: None,
            helper_target_macs: vec![target_mac.into()],
        },
        WolChannelSecretEntry {
            channel_id: "helper-ch".into(),
            label: "Helper".into(),
            secret_dpapi: secret.into(),
            relay_url: None,
            role: WolChannelRole::HelperOnly,
            lan_subnet_cidr: None,
            helper_target_macs: vec![target_mac.into()],
        },
    ]);
    let temp_inv = state.create_temp_invite(30, true);

    let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = probe.local_addr().unwrap();
    let port = addr.port();
    drop(probe);

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let st_clone = state.clone();
    let srv = tokio::spawn(async move {
        let cb_pair = Arc::new(|_: IncomingPairApproval| {});
        let cb_file = Arc::new(|_: IncomingFileReceived| {});
        let cb_chat = Arc::new(|_: IncomingChatMessage| {});
        let _ = run_pairing_bridge_listener_with_shutdown(
            addr,
            st_clone,
            cb_pair,
            cb_file,
            cb_chat,
            shutdown_rx,
        )
        .await;
    });

    for _ in 0..20 {
        if tokio::net::TcpStream::connect(addr).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let now = unix_now_secs();
    let cmd = WolRelayCommand {
        v: 1,
        request_id: "direct-probe-01".into(),
        target_mac: target_mac.into(),
        target_name: "Workstation".into(),
        broadcast_ip: Some("127.0.0.1".into()),
        port: 9,
        issued_at_unix: now,
        sender_name: "Ctrl".into(),
    };
    let (slot_id, env) = encrypt_wol_command(secret, &cmd, 120).unwrap();

    // 1. Reject TempInvite password
    assert!(
        send_direct_wol_relay_on_port(
            "127.0.0.1",
            port,
            &WolDirectRelayRequest {
                access_password: Some(temp_inv.temp_password),
                target_mac: Some(target_mac.into()),
                broadcast_ip: Some("127.0.0.1".into()),
                port: Some(9),
                slot_id: None,
                envelope: None,
            },
        )
        .await
        .is_err()
    );

    // 2. Reject ControllerOnly channel envelope
    let (ctrl_slot, ctrl_env) = encrypt_wol_command(ctrl_only_secret, &cmd, 120).unwrap();
    assert!(
        send_direct_wol_relay_on_port(
            "127.0.0.1",
            port,
            &WolDirectRelayRequest {
                access_password: None,
                target_mac: None,
                broadcast_ip: None,
                port: None,
                slot_id: Some(ctrl_slot),
                envelope: Some(ctrl_env),
            },
        )
        .await
        .is_err()
    );

    // 3. Reject tampered AEAD ciphertext
    let mut bad_env = env.clone();
    let mut ct = decode_base64url(&bad_env.ct).unwrap();
    ct[0] ^= 0xFF;
    bad_env.ct = encode_base64url(&ct);
    assert!(
        send_direct_wol_relay_on_port(
            "127.0.0.1",
            port,
            &WolDirectRelayRequest {
                access_password: None,
                target_mac: None,
                broadcast_ip: None,
                port: None,
                slot_id: Some(slot_id.clone()),
                envelope: Some(bad_env),
            },
        )
        .await
        .is_err()
    );

    // 4. Reject bad password + trigger rate limit on 5th failure (4th, 5th -> next is 429)
    assert!(
        send_direct_wol_relay_on_port(
            "127.0.0.1",
            port,
            &WolDirectRelayRequest {
                access_password: Some("000000".into()),
                target_mac: Some(target_mac.into()),
                broadcast_ip: Some("127.0.0.1".into()),
                port: Some(9),
                slot_id: None,
                envelope: None,
            },
        )
        .await
        .is_err()
    );
    assert!(
        send_direct_wol_relay_on_port(
            "127.0.0.1",
            port,
            &WolDirectRelayRequest {
                access_password: Some("000000".into()),
                target_mac: Some(target_mac.into()),
                broadcast_ip: Some("127.0.0.1".into()),
                port: Some(9),
                slot_id: None,
                envelope: None,
            },
        )
        .await
        .is_err()
    );
    let rl_err = send_direct_wol_relay_on_port(
        "127.0.0.1",
        port,
        &WolDirectRelayRequest {
            access_password: Some("445566".into()), // even valid creds blocked while rate-limited!
            target_mac: Some(target_mac.into()),
            broadcast_ip: Some("127.0.0.1".into()),
            port: Some(9),
            slot_id: None,
            envelope: None,
        },
    )
    .await
    .unwrap_err();
    assert!(rl_err.contains("次数过多"));

    // Verify helper self-MAC exclusion in pure verifier
    let mut local_cache = WolReplayCache::default();
    let self_mac_res = verify_and_decrypt_direct_wol_envelope(
        &state.get_wol_channels(),
        &slot_id,
        &env,
        &[target_mac.to_string()],
        &mut local_cache,
        now,
    );
    assert!(self_mac_res.is_err(), "helper must refuse to wake its own MAC");

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(2), srv).await;
}

#[test]
fn evaluate_wol_readiness_all_edge_branches() {
    let base_eth = WolAdapterSnapshot {
        name: "Ethernet".into(),
        description: "Intel(R) I225-V".into(),
        adapter_guid: "{00000000-0000-0000-0000-000000000001}".into(),
        mac_address: "02:00:00:10:20:30".into(),
        ipv4: Some("192.0.2.10".into()),
        prefix_len: Some(24),
        is_up: true,
        is_wireless: false,
        is_virtual: false,
        wake_on_magic_packet: Some(true),
        shutdown_wake_on_lan: Some(true),
        wake_armed: true,
    };

    // All pass
    let r_pass = evaluate_wol_readiness(&WolHostProbeSnapshot {
        adapters: vec![base_eth.clone()],
        fast_startup_enabled: Some(false),
        powercfg_wake_armed_devices: vec!["Intel(R) I225-V".into()],
        powercfg_error: None,
    });
    assert_eq!(r_pass.overall_status, WolStepStatus::Pass);
    assert_eq!(r_pass.primary_broadcast_ip.as_deref(), Some("192.0.2.255"));

    // Wired NIC link down -> Warn
    let mut down_eth = base_eth.clone();
    down_eth.is_up = false;
    let r_down = evaluate_wol_readiness(&WolHostProbeSnapshot {
        adapters: vec![down_eth],
        fast_startup_enabled: Some(false),
        powercfg_wake_armed_devices: vec![],
        powercfg_error: None,
    });
    assert_eq!(r_down.overall_status, WolStepStatus::Warn);
    assert_eq!(r_down.steps[0].status, WolStepStatus::Warn);

    // Wi-Fi only -> Warn
    let mut wifi = base_eth.clone();
    wifi.is_wireless = true;
    let r_wifi = evaluate_wol_readiness(&WolHostProbeSnapshot {
        adapters: vec![wifi],
        fast_startup_enabled: Some(false),
        powercfg_wake_armed_devices: vec!["Intel(R) I225-V".into()],
        powercfg_error: None,
    });
    assert_eq!(r_wifi.overall_status, WolStepStatus::Warn);
    assert_eq!(r_wifi.steps[0].status, WolStepStatus::Warn);

    // wake_armed = false + HiberbootEnabled = true -> Warn + autofix flag
    let mut disabled_wake = base_eth.clone();
    disabled_wake.wake_armed = false;
    let r_wake_warn = evaluate_wol_readiness(&WolHostProbeSnapshot {
        adapters: vec![disabled_wake],
        fast_startup_enabled: Some(true),
        powercfg_wake_armed_devices: vec![],
        powercfg_error: None,
    });
    assert_eq!(r_wake_warn.overall_status, WolStepStatus::Warn);
    assert_eq!(r_wake_warn.steps[1].status, WolStepStatus::Warn);
    assert_eq!(r_wake_warn.steps[2].status, WolStepStatus::Warn);
    assert!(r_wake_warn.steps[2].can_autofix_fast_startup);

    // No physical NIC -> Fail
    let r_empty = evaluate_wol_readiness(&WolHostProbeSnapshot {
        adapters: vec![],
        fast_startup_enabled: Some(false),
        powercfg_wake_armed_devices: vec![],
        powercfg_error: None,
    });
    assert_eq!(r_empty.overall_status, WolStepStatus::Fail);
    assert_eq!(r_empty.steps[0].status, WolStepStatus::Fail);
    assert_eq!(r_empty.steps[1].status, WolStepStatus::Fail);
    assert_eq!(r_empty.steps[3].status, WolStepStatus::Fail);
}

#[test]
fn diagnostics_privacy_sanitization_redacts_all_r1_r3_secrets() {
    let sample = r#"{
      "access_password": "123456",
      "sunshine_username": "fd_admin",
      "sunshine_password": "dpapi-lm:v1:deadbeef",
      "ipc_token": "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789",
      "wol_helper_enabled": true,
      "wol_channels": [
        {
          "channel_id": "ch01",
          "wol_channel_secret": "plain-secret-value",
          "secret_dpapi": "dpapi:v1:cafebabe"
        }
      ],
      "tailscale_auth_key": "tskey-auth-kSynthetic123456"
    }"#;
    let (clean, count) = sanitize_json_text(sample);
    assert!(count >= 6);
    for secret in [
        "123456",
        "fd_admin",
        "deadbeef",
        "abcdef0123456789",
        "plain-secret-value",
        "cafebabe",
        "tskey-auth-kSynthetic123456",
    ] {
        assert!(!clean.contains(secret), "diagnostics leaked {secret}");
    }
    assert!(clean.contains("\"wol_helper_enabled\": true"));

    let (ini_clean, ini_count) = sanitize_key_value_text(
        "wol_channel_secret=supersecret123\nipc_token=tokensecret456\nbitrate=50000\n",
    );
    assert_eq!(ini_count, 2);
    assert!(!ini_clean.contains("supersecret123"));
    assert!(!ini_clean.contains("tokensecret456"));
    assert!(ini_clean.contains("bitrate=50000"));
}

#[tokio::test]
async fn wake_lan_direct_loopback_sends_exact_102_bytes() {
    let rx = TokioUdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = rx.local_addr().unwrap().port();
    let mac = [0x02, 0x00, 0x00, 0x12, 0x34, 0x56];

    let routes = wake_lan_direct(&mac, Some(Ipv4Addr::LOCALHOST), port, &[Ipv4Addr::LOCALHOST])
        .unwrap();
    assert!(!routes.is_empty());

    let mut buf = [0u8; 256];
    let (n, _) = tokio::time::timeout(Duration::from_secs(2), rx.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n, 102);
    assert_eq!(&buf[..n], &build_magic_packet(&mac));
}
