use std::fs::{self, File};
use std::future::Future;
use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch};
use zip::write::SimpleFileOptions;

use finedesk_core::engines::daemon::{
    BridgeHandle, BridgeRunner, DAEMON_IPC_TOKEN_HEADER, DaemonConfigSnapshot, DaemonIpcClient,
    DaemonStoragePaths, DaemonSupervisorOptions, GuardCheckOutcome, PidVerifier, SystemGuardOps,
    ensure_or_load_ipc_token, load_daemon_config_snapshot, read_ipc_token_for_client,
    reject_reparse_point, run_daemon_supervisor, save_daemon_config_snapshot,
};
use finedesk_core::engines::updater::{
    MockInstallerLauncher, UpdateCheckConfig, UpdatePackageSpec, UpdateStage, UpdateStateSnapshot,
    UpdaterManager, check_update_with_fallback, compute_file_sha256, download_and_verify_update,
    execute_verified_update_install,
};
#[cfg(windows)]
use finedesk_core::platform::windows::autostart::AutoStartStatus;
#[cfg(windows)]
use finedesk_core::platform::windows::dpapi::{
    DPAPI_MACHINE_PREFIX, DPAPI_PREFIX, dpapi_decrypt_machine_string, dpapi_decrypt_string,
    dpapi_encrypt_machine_string, dpapi_encrypt_string,
};
#[cfg(windows)]
use finedesk_core::platform::windows::uac::{
    ElevatedApplyPlan, ElevatedUpdateInstall, execute_elevated_update_install_with,
};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "finedesk_challenger_{tag}_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "finedesk_challenger_{tag}_{}_{}",
        std::process::id(),
        nanos
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

// ---------------------------------------------------------------------------
// R1 Test Doubles
// ---------------------------------------------------------------------------

struct StubGuardOps;
impl SystemGuardOps for StubGuardOps {
    fn ensure_sunshine_running(&self) -> GuardCheckOutcome {
        GuardCheckOutcome {
            ok: true,
            detail: "stub sunshine ok".into(),
            remediated: false,
        }
    }
    fn ensure_tailscale_unattended(&self) -> GuardCheckOutcome {
        GuardCheckOutcome {
            ok: true,
            detail: "stub tailscale ok".into(),
            remediated: false,
        }
    }
}

struct StubBridgeRunner {
    starts: AtomicUsize,
    active: Arc<AtomicBool>,
    start_delay: Duration,
}

impl StubBridgeRunner {
    fn new(start_delay: Duration) -> Self {
        Self {
            starts: AtomicUsize::new(0),
            active: Arc::new(AtomicBool::new(false)),
            start_delay,
        }
    }
}

impl BridgeRunner for StubBridgeRunner {
    fn start_bridge(
        &self,
        _config: DaemonConfigSnapshot,
    ) -> Pin<Box<dyn Future<Output = Result<BridgeHandle, String>> + Send + '_>> {
        let starts = self.starts.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = starts;
        let active = self.active.clone();
        let delay = self.start_delay;
        Box::pin(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .map_err(|e| format!("bind failed: {e}"))?;
            let addr = listener.local_addr().unwrap();
            active.store(true, Ordering::SeqCst);
            let (tx, mut rx) = watch::channel(false);
            let join = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = listener.accept() => {}
                        _ = rx.changed() => {
                            if *rx.borrow() {
                                break;
                            }
                        }
                    }
                }
                drop(listener);
                active.store(false, Ordering::SeqCst);
            });
            Ok(BridgeHandle::new(tx, join, Some(addr)))
        })
    }
}

struct StubPidVerifier {
    live_pids: Mutex<Vec<u32>>,
}

impl StubPidVerifier {
    fn new(pids: Vec<u32>) -> Self {
        Self {
            live_pids: Mutex::new(pids),
        }
    }
    fn set_pids(&self, pids: Vec<u32>) {
        *self.live_pids.lock().unwrap() = pids;
    }
}

impl PidVerifier for StubPidVerifier {
    fn is_live_non_session0_pid(&self, pid: u32) -> bool {
        pid != 0 && self.live_pids.lock().unwrap().contains(&pid)
    }
}

async fn raw_http_request(addr: SocketAddr, method: &str, path: &str, token: Option<&str>, body: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n");
    if let Some(t) = token {
        req.push_str(&format!("{DAEMON_IPC_TOKEN_HEADER}: {t}\r\n"));
    }
    if !body.is_empty() {
        req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
    }
    req.push_str("Connection: close\r\n\r\n");
    req.push_str(body);
    stream.write_all(req.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf).into_owned();
    let (head, resp_body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    (code, resp_body.to_string())
}

// ---------------------------------------------------------------------------
// R1 Probes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn r1_ipc_auth_and_authorization_boundary_checks() {
    let base = unique_temp_dir("r1_ipc_auth");
    let paths = DaemonStoragePaths::from_base_dir(base.clone(), false);
    let pid_verifier = Arc::new(StubPidVerifier::new(vec![1001, 2002]));
    let bridge_runner = Arc::new(StubBridgeRunner::new(Duration::ZERO));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (ready_tx, ready_rx) = oneshot::channel();

    let opts = DaemonSupervisorOptions {
        ipc_bind_addr: "127.0.0.1:0".parse().unwrap(),
        session_mode: "test".into(),
        heartbeat_timeout: Duration::from_secs(5),
        guard_interval: Duration::from_secs(30),
        boot_guard_retry_delays: vec![Duration::ZERO],
        monitor_poll_interval: Duration::from_millis(50),
    };

    let paths_bg = paths.clone();
    let pv_bg = pid_verifier.clone();
    let br_bg = bridge_runner.clone();
    let sup = tokio::spawn(async move {
        run_daemon_supervisor(
            paths_bg,
            opts,
            Arc::new(StubGuardOps),
            br_bg,
            pv_bg,
            shutdown_rx,
            Some(ready_tx),
        )
        .await
    });

    let addr = ready_rx.await.unwrap();
    let valid_token = read_ipc_token_for_client(&paths).unwrap();

    // 1. Missing token -> 401
    let (code, _) = raw_http_request(addr, "GET", "/v1/daemon/status", None, "").await;
    assert_eq!(code, 401, "missing token must return 401");

    // 2. Wrong token (same 64-char length & short length) -> 401
    let wrong_token = "f".repeat(64);
    let (code, _) = raw_http_request(addr, "GET", "/v1/daemon/status", Some(&wrong_token), "").await;
    assert_eq!(code, 401, "wrong 64-hex token must return 401");

    let (code, _) = raw_http_request(addr, "POST", "/v1/daemon/handover", Some("short"), r#"{"tray_pid":1001}"#).await;
    assert_eq!(code, 401, "short wrong token must return 401");

    // 3. Valid token but invalid/Session-0 PID on handover -> 403
    let (code, _) = raw_http_request(addr, "POST", "/v1/daemon/handover", Some(&valid_token), r#"{"tray_pid":0}"#).await;
    assert_eq!(code, 403, "PID 0 handover must return 403");

    let (code, _) = raw_http_request(addr, "POST", "/v1/daemon/handover", Some(&valid_token), r#"{"tray_pid":9999}"#).await;
    assert_eq!(code, 403, "dead/unknown PID handover must return 403");

    // 4. Heartbeat before handover -> 409 Conflict
    let (code, _) = raw_http_request(addr, "POST", "/v1/daemon/heartbeat", Some(&valid_token), r#"{"tray_pid":1001}"#).await;
    assert_eq!(code, 409, "heartbeat while daemon owns bridge must return 409");

    // 5. Handover to 1001 succeeds, then foreign live PID 2002 cannot heartbeat (409) or release (403)
    let client = DaemonIpcClient::from_storage(&paths, addr).unwrap();
    let st = client.handover(1001).await.unwrap();
    assert_eq!(st.bridge_owner, "tray_ui");

    let (code, _) = raw_http_request(addr, "POST", "/v1/daemon/heartbeat", Some(&valid_token), r#"{"tray_pid":2002}"#).await;
    assert_eq!(code, 409, "foreign PID heartbeat must return 409");

    let (code, _) = raw_http_request(addr, "POST", "/v1/daemon/release", Some(&valid_token), r#"{"tray_pid":2002}"#).await;
    assert_eq!(code, 403, "foreign PID release while owner alive must return 403");

    // 6. Unknown endpoint -> 404; non-loopback bind rejected
    let (code, _) = raw_http_request(addr, "GET", "/v1/daemon/nope", Some(&valid_token), "").await;
    assert_eq!(code, 404);

    let (_, rx_dummy) = watch::channel(false);
    let bad_opts = DaemonSupervisorOptions {
        ipc_bind_addr: "0.0.0.0:0".parse().unwrap(),
        ..Default::default()
    };
    let bind_err = run_daemon_supervisor(
        paths.clone(),
        bad_opts,
        Arc::new(StubGuardOps),
        Arc::new(StubBridgeRunner::new(Duration::ZERO)),
        pid_verifier,
        rx_dummy,
        None,
    )
    .await
    .unwrap_err();
    assert!(bind_err.contains("127.0.0.1"));

    let _ = shutdown_tx.send(true);
    let _ = sup.await;
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn r1_concurrent_handover_heartbeat_release_and_dead_pid_reclaim() {
    let base = unique_temp_dir("r1_concurrency");
    let paths = DaemonStoragePaths::from_base_dir(base.clone(), false);
    let pid_verifier = Arc::new(StubPidVerifier::new(vec![4242]));
    let bridge_runner = Arc::new(StubBridgeRunner::new(Duration::from_millis(5)));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (ready_tx, ready_rx) = oneshot::channel();

    let opts = DaemonSupervisorOptions {
        ipc_bind_addr: "127.0.0.1:0".parse().unwrap(),
        session_mode: "test".into(),
        heartbeat_timeout: Duration::from_millis(200),
        guard_interval: Duration::from_secs(30),
        boot_guard_retry_delays: vec![Duration::ZERO],
        monitor_poll_interval: Duration::from_millis(30),
    };

    let paths_bg = paths.clone();
    let pv_bg = pid_verifier.clone();
    let br_bg = bridge_runner.clone();
    let sup = tokio::spawn(async move {
        run_daemon_supervisor(
            paths_bg,
            opts,
            Arc::new(StubGuardOps),
            br_bg,
            pv_bg,
            shutdown_rx,
            Some(ready_tx),
        )
        .await
    });

    let addr = ready_rx.await.unwrap();
    let client = DaemonIpcClient::from_storage(&paths, addr).unwrap();

    // Burst concurrent handover / heartbeat / release / status calls
    let mut tasks = Vec::new();
    for i in 0..12 {
        let c = client.clone();
        tasks.push(tokio::spawn(async move {
            match i % 4 {
                0 => {
                    let _ = c.handover(4242).await;
                }
                1 => {
                    let _ = c.heartbeat(4242).await;
                }
                2 => {
                    let _ = c.release(4242).await;
                }
                _ => {
                    let _ = c.status().await;
                }
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }

    // Re-establish clean handover, then simulate Tray process death (PID disappears before heartbeat timeout)
    let st = client.handover(4242).await.unwrap();
    assert_eq!(st.bridge_owner, "tray_ui");
    assert!(!bridge_runner.active.load(Ordering::SeqCst));

    pid_verifier.set_pids(vec![]); // PID died immediately!
    tokio::time::sleep(Duration::from_millis(100)).await;
    let st_after_death = client.status().await.unwrap();
    assert_eq!(
        st_after_death.bridge_owner, "daemon",
        "dead tray PID must trigger immediate Session 0 reclaim even before heartbeat timeout"
    );
    assert!(bridge_runner.active.load(Ordering::SeqCst));

    let _ = shutdown_tx.send(true);
    let _ = sup.await;
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn r1_probe_sync_config_vs_handover_race_invariant() {
    let guard = TempDirGuard::new("r1_sync_handover_race");
    let base = guard.path().clone();
    let paths = DaemonStoragePaths::from_base_dir(base.clone(), false);
    let pid_verifier = Arc::new(StubPidVerifier::new(vec![4242]));
    // Slow bridge startup exaggerates any TOCTOU window between state check and bridge_lock
    let bridge_runner = Arc::new(StubBridgeRunner::new(Duration::from_millis(80)));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (ready_tx, ready_rx) = oneshot::channel();

    let opts = DaemonSupervisorOptions {
        ipc_bind_addr: "127.0.0.1:0".parse().unwrap(),
        session_mode: "test".into(),
        heartbeat_timeout: Duration::from_secs(10),
        guard_interval: Duration::from_secs(30),
        boot_guard_retry_delays: vec![Duration::ZERO],
        monitor_poll_interval: Duration::from_millis(100),
    };

    let paths_bg = paths.clone();
    let br_bg = bridge_runner.clone();
    let sup = tokio::spawn(async move {
        run_daemon_supervisor(
            paths_bg,
            opts,
            Arc::new(StubGuardOps),
            br_bg,
            pid_verifier,
            shutdown_rx,
            Some(ready_tx),
        )
        .await
    });

    let addr = ready_rx.await.unwrap();
    let client = DaemonIpcClient::from_storage(&paths, addr).unwrap();

    // Launch sync_config #1 (holds bridge_lock for 80ms), then handover, then sync_config #2
    let c1 = client.clone();
    let c2 = client.clone();
    let c3 = client.clone();
    let (r_sync1, r_handover, r_sync2) = tokio::join!(
        async move {
            c1.sync_config(&DaemonConfigSnapshot {
                host_name: "RaceHost1".into(),
                ..Default::default()
            })
            .await
        },
        async move {
            tokio::time::sleep(Duration::from_millis(15)).await;
            c2.handover(4242).await
        },
        async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            c3.sync_config(&DaemonConfigSnapshot {
                host_name: "RaceHost2".into(),
                ..Default::default()
            })
            .await
        }
    );
    assert!(r_sync1.is_ok());
    assert!(r_handover.is_ok());
    assert!(r_sync2.is_ok());

    let final_st = client.status().await.unwrap();
    let bridge_active = bridge_runner.active.load(Ordering::SeqCst);
    // Invariant: bridge_owner == "tray_ui" MUST imply daemon bridge is stopped, and
    // bridge_owner == "daemon" MUST imply daemon bridge is active (no split-brain).
    if final_st.bridge_owner == "tray_ui" {
        assert!(
            !bridge_active,
            "SPLIT-BRAIN BUG: bridge_owner=tray_ui but daemon bridge is still active!"
        );
    } else {
        assert!(bridge_active);
    }
    // Check whether handover stayed honored or got clobbered by sync_config:
    // (Record empirically via assert if invariant should hold)
    assert_eq!(
        final_st.bridge_owner, "tray_ui",
        "RACE BUG: concurrent sync_config clobbered handover back to bridge_owner=daemon (bridge_active={bridge_active})!"
    );

    let _ = shutdown_tx.send(true);
    let _ = sup.await;
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn r1_reparse_point_symlink_and_traversal_checks() {
    let guard = TempDirGuard::new("r1_reparse");
    let base = guard.path().clone();
    let real_dir = base.join("real");
    let junction_dir = base.join("junction_base");
    fs::create_dir_all(&real_dir).unwrap();

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let cmd = format!(
            "mklink /J \"{}\" \"{}\"",
            junction_dir.display(),
            real_dir.display()
        );
        let out = std::process::Command::new("cmd.exe")
            .args(["/C", &cmd])
            .creation_flags(0x0800_0000)
            .output()
            .unwrap();
        if out.status.success() {
            let paths = DaemonStoragePaths::from_base_dir(junction_dir.clone(), false);
            assert!(
                save_daemon_config_snapshot(&paths, &DaemonConfigSnapshot::default()).is_err(),
                "save_daemon_config_snapshot must reject junction base_dir"
            );
            assert!(
                load_daemon_config_snapshot(&paths).is_err(),
                "load_daemon_config_snapshot must reject junction base_dir"
            );
            assert!(
                ensure_or_load_ipc_token(&paths).is_err(),
                "ensure_or_load_ipc_token must reject junction base_dir"
            );
            assert!(
                read_ipc_token_for_client(&paths).is_err(),
                "read_ipc_token_for_client must reject junction base_dir"
            );
            let _ = fs::remove_dir(&junction_dir);
        }
    }

    // Probe ParentDir (`..`) traversal on reject_reparse_point
    let traversal_target = base.join("FineDesk").join("..").join("escaped").join("service-state.json");
    let traversal_res = reject_reparse_point(&traversal_target);
    assert!(
        traversal_res.is_err(),
        "TRAVERSAL BUG: reject_reparse_point accepted ParentDir `..` path: {:?}",
        traversal_target
    );

    let _ = fs::remove_dir_all(&base);
}

#[cfg(windows)]
#[test]
fn r1_dpapi_machine_vs_user_cross_decryption_rejection() {
    let secret = "FineDesk_CrossScope_Probe_2026!";
    let user_ct = dpapi_encrypt_string(secret).unwrap();
    let machine_ct = dpapi_encrypt_machine_string(secret).unwrap();

    assert!(user_ct.starts_with(DPAPI_PREFIX));
    assert!(machine_ct.starts_with(DPAPI_MACHINE_PREFIX));

    // 1. CurrentUser ciphertext -> Machine decrypt MUST fail (both original and relabeled prefix)
    assert!(dpapi_decrypt_machine_string(&user_ct).is_err());
    let user_hex = user_ct.strip_prefix(DPAPI_PREFIX).unwrap();
    assert!(dpapi_decrypt_machine_string(&format!("{DPAPI_MACHINE_PREFIX}{user_hex}")).is_err());

    // 2. Machine ciphertext relabeled to CurrentUser prefix MUST fail (entropy mismatch)
    let machine_hex = machine_ct.strip_prefix(DPAPI_MACHINE_PREFIX).unwrap();
    assert!(dpapi_decrypt_string(&format!("{DPAPI_PREFIX}{machine_hex}")).is_err());

    // 3. Machine ciphertext passed directly to dpapi_decrypt_string MUST NOT leak plaintext
    let user_res = dpapi_decrypt_string(&machine_ct);
    if let Ok((out, was_enc)) = &user_res {
        assert!(!was_enc);
        assert_ne!(out, secret);
    }
    // Check whether dpapi_decrypt_string rejects dpapi-lm:v1: with Err (strict cross-scope check)
    assert!(
        user_res.is_err(),
        "ASYMMETRY: dpapi_decrypt_string did not reject dpapi-lm:v1: prefix (returned Ok({:?}))",
        user_res
    );

    // 4. Corrupted / truncated ciphertexts fail cleanly
    assert!(dpapi_decrypt_machine_string("dpapi-lm:v1:").is_err());
    assert!(dpapi_decrypt_machine_string("dpapi-lm:v1:zzzz").is_err());
    assert!(dpapi_decrypt_machine_string("dpapi-lm:v1:deadbeef").is_err());
}

#[cfg(windows)]
#[test]
fn r1_legacy_json_compat_and_elevated_update_sha256_tamper_rejection() {
    // 1. Pre-R1 AutoStartStatus JSON without new fields
    let legacy_autostart = r#"{
        "enabled": true,
        "matches_current_exe": true,
        "starts_minimized": true,
        "registered_command": "\"D:\\FineDesk\\FineDesk.exe\" --minimized",
        "current_exe_path": "D:\\FineDesk\\FineDesk.exe"
    }"#;
    let parsed_as: AutoStartStatus = serde_json::from_str(legacy_autostart).unwrap();
    assert!(parsed_as.enabled);
    assert!(!parsed_as.blocked_by_task_manager);
    assert!(!parsed_as.service_installed);
    assert_eq!(parsed_as.autostart_mode, "");

    // 2. Pre-R1/M2 ElevatedApplyPlan JSON
    let legacy_plan = r#"{
        "sync_refresh_rate": false,
        "use_nvenc": false,
        "restart_sunshine_service": false,
        "enable_scoped_rdp_100_64": false,
        "status_output_path": "D:\\Temp\\status.json"
    }"#;
    let parsed_plan: ElevatedApplyPlan = serde_json::from_str(legacy_plan).unwrap();
    assert!(parsed_plan.finedesk_service_action.is_none());
    assert!(!parsed_plan.disable_fast_startup_hiberboot);
    assert!(parsed_plan.elevated_update_install.is_none());

    // 3. ElevatedUpdateInstall rejects tampered file & empty/short hash BEFORE stop/run
    let tmp = unique_temp_dir("r1_elevated_sha");
    let installer = tmp.join("FineDesk_setup.exe");
    fs::write(&installer, b"legit-installer-bytes").unwrap();
    let real_sha = sha256_hex(b"legit-installer-bytes");

    for bad_hash in ["", "abcd", &"f".repeat(64)] {
        let mut stop_called = false;
        let mut run_called = false;
        let spec = ElevatedUpdateInstall {
            installer_path: installer.to_string_lossy().into_owned(),
            expected_sha256: bad_hash.into(),
            silent_args: vec!["/S".into()],
            wait_for_pid: Some(1234),
            stop_service_before_install: true,
            start_service_after_install: true,
            relaunch_exe_path: None,
        };
        let (ok, _) = execute_elevated_update_install_with(
            &spec,
            |_, _| {},
            || {
                stop_called = true;
                Ok(())
            },
            |_, _| {
                run_called = true;
                Ok(0)
            },
            || Ok(()),
            |_| Ok(()),
        );
        assert!(!ok);
        assert!(!stop_called);
        assert!(!run_called);
    }

    // Tamper on disk after obtaining valid hash
    fs::write(&installer, b"tampered-installer-bytes").unwrap();
    let mut run_called = false;
    let spec = ElevatedUpdateInstall {
        installer_path: installer.to_string_lossy().into_owned(),
        expected_sha256: real_sha,
        silent_args: vec!["/S".into()],
        wait_for_pid: None,
        stop_service_before_install: true,
        start_service_after_install: true,
        relaunch_exe_path: None,
    };
    let (ok, logs) = execute_elevated_update_install_with(
        &spec,
        |_, _| {},
        || Ok(()),
        |_, _| {
            run_called = true;
            Ok(0)
        },
        || Ok(()),
        |_| Ok(()),
    );
    assert!(!ok);
    assert!(!run_called);
    assert!(logs.iter().any(|l| l.contains("SHA-256")));

    let _ = fs::remove_dir_all(&tmp);
}

// ---------------------------------------------------------------------------
// R2 Mock HTTP & Probes
// ---------------------------------------------------------------------------

type HttpHandler =
    Arc<dyn Fn(&str) -> Pin<Box<dyn Future<Output = (u16, String, Vec<u8>)> + Send>> + Send + Sync>;

async fn spawn_async_mock_http(handler: HttpHandler) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://127.0.0.1:{}", addr.port());
    let join = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let h = handler.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .to_string();
                let (code, ctype, body) = h(&path).await;
                let reason = match code {
                    200 => "OK",
                    503 => "Service Unavailable",
                    _ => "Error",
                };
                let head = format!(
                    "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(&body).await;
            });
        }
    });
    (base, join)
}

fn r2_cfg(base: &str, dl_dir: PathBuf) -> UpdateCheckConfig {
    UpdateCheckConfig {
        current_version: "0.1.0".into(),
        github_api_url: format!("{base}/releases/latest"),
        fallback_manifest_url: format!("{base}/latest.json"),
        fallback_release_page_url: "https://github.com/FineDesk/FineDesk/releases".into(),
        allow_loopback_http: true,
        is_portable: false,
        service_installed: false,
        download_dir: dl_dir,
        staging_dir: None,
        request_timeout_secs: 2,
        download_timeout_secs: 10,
        platform_key: "windows-x86_64".into(),
    }
}

#[tokio::test]
async fn r2_primary_503_timeout_and_corrupt_json_fall_back_to_latest_json() {
    let tmp = unique_temp_dir("r2_fallbacks");
    let payload = b"authentic-v0.2.0-setup";
    let sha = sha256_hex(payload);
    let mode = Arc::new(AtomicUsize::new(0)); // 0=503, 1=timeout, 2=corrupt json
    let base_holder = Arc::new(Mutex::new(String::new()));

    let m = mode.clone();
    let bh = base_holder.clone();
    let sha_c = sha.clone();
    let (base, srv) = spawn_async_mock_http(Arc::new(move |path| {
        let mode_val = m.load(Ordering::SeqCst);
        let base_url = bh.lock().unwrap().clone();
        let sha_inner = sha_c.clone();
        let path_owned = path.to_string();
        Box::pin(async move {
            match path_owned.as_str() {
                "/releases/latest" => match mode_val {
                    0 => (503, "text/plain".into(), b"503".to_vec()),
                    1 => {
                        tokio::time::sleep(Duration::from_secs(4)).await;
                        (200, "application/json".into(), b"{}".to_vec())
                    }
                    _ => (200, "application/json".into(), b"{corrupt json!!!".to_vec()),
                },
                "/latest.json" => {
                    let manifest = serde_json::json!({
                        "schema_version": 1,
                        "version": "0.2.0",
                        "platforms": {
                            "windows-x86_64": {
                                "installer_url": format!("{base_url}/dl/setup.exe"),
                                "sha256": sha_inner,
                                "size_bytes": payload.len(),
                                "installer_kind": "nsis_exe",
                                "silent_args": ["/S"]
                            }
                        }
                    });
                    (200, "application/json".into(), manifest.to_string().into_bytes())
                }
                _ => (404, "text/plain".into(), b"404".to_vec()),
            }
        })
    }))
    .await;
    *base_holder.lock().unwrap() = base.clone();
    let cfg = r2_cfg(&base, tmp.clone());

    for m_idx in [0usize, 1, 2] {
        mode.store(m_idx, Ordering::SeqCst);
        let snap = check_update_with_fallback(&cfg, None, false).await;
        assert_eq!(snap.stage, UpdateStage::Available, "mode {m_idx} failed");
        assert_eq!(snap.source.as_deref(), Some("accelerated_manifest"));
        assert!(snap.one_click_supported);
        assert_eq!(snap.package.as_ref().unwrap().sha256, sha);
    }

    srv.abort();
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn r2_anti_downgrade_and_placeholder_sha256_block_install() {
    let tmp = unique_temp_dir("r2_downgrade_placeholder");
    let old_sha = sha256_hex(b"old-0.2.5");
    let scenario = Arc::new(AtomicUsize::new(0));
    let base_holder = Arc::new(Mutex::new(String::new()));

    let sc = scenario.clone();
    let bh = base_holder.clone();
    let old_sha_c = old_sha.clone();
    let (base, srv) = spawn_async_mock_http(Arc::new(move |path| {
        let sc_val = sc.load(Ordering::SeqCst);
        let base_url = bh.lock().unwrap().clone();
        let old_sha_i = old_sha_c.clone();
        let path_owned = path.to_string();
        Box::pin(async move {
            if sc_val == 0 {
                // Primary 0.3.0 without SHA256SUMS, latest.json has 0.2.5
                match path_owned.as_str() {
                    "/releases/latest" => (
                        200,
                        "application/json".into(),
                        serde_json::json!({
                            "tag_name": "v0.3.0",
                            "html_url": "https://github.com/FineDesk/FineDesk/releases/tag/v0.3.0",
                            "assets": [{
                                "name": "FineDesk_0.3.0_x64-setup.exe",
                                "browser_download_url": format!("{base_url}/dl/setup.exe"),
                                "size": 100
                            }]
                        })
                        .to_string()
                        .into_bytes(),
                    ),
                    "/latest.json" => (
                        200,
                        "application/json".into(),
                        serde_json::json!({
                            "schema_version": 1,
                            "version": "0.2.5",
                            "platforms": {
                                "windows-x86_64": {
                                    "installer_url": format!("{base_url}/dl/025.exe"),
                                    "sha256": old_sha_i,
                                    "size_bytes": 9,
                                    "installer_kind": "nsis_exe",
                                    "silent_args": ["/S"]
                                }
                            }
                        })
                        .to_string()
                        .into_bytes(),
                    ),
                    _ => (404, "text/plain".into(), b"404".to_vec()),
                }
            } else {
                // Primary 503, latest.json derived from real website/latest.json with placeholder sha256: ""
                let mut placeholder_manifest: serde_json::Value =
                    serde_json::from_str(include_str!("../../../website/latest.json")).unwrap();
                if let Some(win) = placeholder_manifest
                    .get_mut("platforms")
                    .and_then(|p| p.get_mut("windows-x86_64"))
                    .and_then(|w| w.as_object_mut())
                {
                    win.insert("sha256".into(), serde_json::Value::String(String::new()));
                    win.insert("size_bytes".into(), serde_json::json!(0));
                }
                match path_owned.as_str() {
                    "/releases/latest" => (503, "text/plain".into(), b"down".to_vec()),
                    "/latest.json" => (
                        200,
                        "application/json".into(),
                        placeholder_manifest.to_string().into_bytes(),
                    ),
                    _ => (404, "text/plain".into(), b"404".to_vec()),
                }
            }
        })
    }))
    .await;
    *base_holder.lock().unwrap() = base.clone();

    let cfg = r2_cfg(&base, tmp.clone());

    // Case 1: Primary 0.3.0 without SHA256 vs latest.json 0.2.5
    scenario.store(0, Ordering::SeqCst);
    let mgr = UpdaterManager::new(cfg.clone(), None);
    let s1 = mgr.check_for_update(true, |_| {}).await;
    assert_eq!(s1.stage, UpdateStage::Available);
    assert_eq!(s1.latest_version.as_deref(), Some("0.3.0"));
    assert!(s1.package.is_none());
    assert!(!s1.one_click_supported);
    assert!(mgr.download_update(|_| {}).await.is_err());

    // Case 2: Actual website/latest.json with sha256: ""
    scenario.store(1, Ordering::SeqCst);
    let mgr2 = UpdaterManager::new(cfg, None);
    let s2 = mgr2.check_for_update(true, |_| {}).await;
    assert_eq!(s2.stage, UpdateStage::Available);
    assert_eq!(s2.latest_version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
    assert!(s2.package.is_none());
    assert!(!s2.one_click_supported);
    assert!(mgr2.download_update(|_| {}).await.is_err());

    srv.abort();
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn r2_corrupt_part_and_toctou_disk_tamper_and_portable_nsis_blocked() {
    let guard = TempDirGuard::new("r2_tamper_portable");
    let tmp = guard.path().clone();
    let good_bytes = b"authentic-installer-payload".to_vec();
    let good_sha = sha256_hex(&good_bytes);
    let serve_good = Arc::new(AtomicBool::new(false));

    let sg = serve_good.clone();
    let gb = good_bytes.clone();
    let (base, srv) = spawn_async_mock_http(Arc::new(move |path| {
        let good = sg.load(Ordering::SeqCst);
        let gbytes = gb.clone();
        let path_owned = path.to_string();
        Box::pin(async move {
            match path_owned.as_str() {
                "/setup.exe" => {
                    if good {
                        (200, "application/octet-stream".into(), gbytes)
                    } else {
                        (200, "application/octet-stream".into(), b"corrupt-evil-bytes".to_vec())
                    }
                }
                _ => (404, "text/plain".into(), b"404".to_vec()),
            }
        })
    }))
    .await;

    let cfg = r2_cfg(&base, tmp.clone());

    // 1. Corrupt download -> .part deleted, Error stage, launcher never called
    let pkg = UpdatePackageSpec {
        installer_url: format!("{base}/setup.exe"),
        mirror_urls: vec![],
        sha256: good_sha.clone(),
        size_bytes: good_bytes.len() as u64,
        installer_kind: "nsis_exe".into(),
        silent_args: vec!["/S".into()],
        file_name: Some("FineDesk_0.2.0_x64-setup.exe".into()),
    };
    let mgr = UpdaterManager::new(cfg.clone(), None);
    {
        // Set state via check_for_update-like package injection: use check? Let's test via download_and_verify_update + UpdaterManager
    }
    // Pre-plant stale .part to ensure it gets cleaned
    fs::write(tmp.join("FineDesk_0.2.0_x64-setup.exe.part"), b"stale").unwrap();
    let err = download_and_verify_update(&cfg, &pkg, |_, _, _| {})
        .await
        .unwrap_err();
    assert!(err.contains("SHA-256"));
    assert!(!tmp.join("FineDesk_0.2.0_x64-setup.exe.part").exists());
    assert!(!tmp.join("FineDesk_0.2.0_x64-setup.exe").exists());

    // 2. Valid download followed by TOCTOU tamper on disk -> blocked before InstallerLauncher
    serve_good.store(true, Ordering::SeqCst);
    let verified = download_and_verify_update(&cfg, &pkg, |_, _, _| {})
        .await
        .unwrap();
    assert_eq!(verified.sha256, good_sha);
    fs::write(&verified.installer_path, b"post-download-toctou-tamper").unwrap();

    let mut snap = UpdateStateSnapshot::idle(&cfg, None);
    snap.stage = UpdateStage::ReadyToInstall;
    snap.package = Some(pkg.clone());
    snap.verified_installer_path = Some(verified.installer_path.to_string_lossy().into_owned());
    snap.verified_sha256 = Some(good_sha.clone());

    let launcher = MockInstallerLauncher::default();
    let toctou_err = execute_verified_update_install(&cfg, &snap, &launcher).unwrap_err();
    assert!(toctou_err.contains("二次校验失败"));
    assert_eq!(launcher.total_calls(), 0);
    assert!(!verified.installer_path.exists());

    // 3. Portable mode blocks NSIS /S even with valid verified installer on disk
    let verified2 = download_and_verify_update(&cfg, &pkg, |_, _, _| {})
        .await
        .unwrap();
    let portable_cfg = UpdateCheckConfig {
        is_portable: true,
        ..cfg.clone()
    };
    let mut snap2 = UpdateStateSnapshot::idle(&portable_cfg, None);
    snap2.package = Some(pkg);
    snap2.verified_installer_path = Some(verified2.installer_path.to_string_lossy().into_owned());
    snap2.verified_sha256 = Some(verified2.sha256.clone());

    let p_err = execute_verified_update_install(&portable_cfg, &snap2, &launcher).unwrap_err();
    assert!(p_err.contains(".portable"));
    assert_eq!(launcher.total_calls(), 0);

    // 4. Probe zip-slip with leading slash/backslash (`Component::RootDir`) in portable_zip
    let bad_zip = tmp.join("bad_rootdir_portable.zip");
    {
        let f = File::create(&bad_zip).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        // Use a harmless nested path starting with `/` (or `\`) — wait: do NOT write outside tmp;
        // first check what Path::join does on Windows!
        zw.start_file("/finedesk_zipslip_probe_nonexistent_dir/test.txt", SimpleFileOptions::default())
            .unwrap();
        zw.write_all(b"probe").unwrap();
        zw.finish().unwrap();
    }
    let bad_zip_sha = compute_file_sha256(&bad_zip).unwrap();
    let staging = tmp.join("staging");
    let zip_cfg = UpdateCheckConfig {
        is_portable: true,
        staging_dir: Some(staging.clone()),
        ..cfg
    };
    let zip_pkg = UpdatePackageSpec {
        installer_url: "https://finedesk.cc/portable.zip".into(),
        mirror_urls: vec![],
        sha256: bad_zip_sha.clone(),
        size_bytes: fs::metadata(&bad_zip).unwrap().len(),
        installer_kind: "portable_zip".into(),
        silent_args: vec![],
        file_name: Some("bad_rootdir_portable.zip".into()),
    };
    let mut zip_snap = UpdateStateSnapshot::idle(&zip_cfg, None);
    zip_snap.package = Some(zip_pkg);
    zip_snap.verified_installer_path = Some(bad_zip.to_string_lossy().into_owned());
    zip_snap.verified_sha256 = Some(bad_zip_sha);

    let zip_res = execute_verified_update_install(&zip_cfg, &zip_snap, &launcher);
    // Clean up if it escaped to drive root!
    let drive_escaped = PathBuf::from("/finedesk_zipslip_probe_nonexistent_dir");
    if drive_escaped.exists() {
        let _ = fs::remove_dir_all(&drive_escaped);
    }
    assert!(
        zip_res.is_err(),
        "ZIP-SLIP BUG: extract_portable_zip_safe allowed RootDir entry `/...` (escaped staging dir)!"
    );

    let _ = mgr;
    srv.abort();
    let _ = fs::remove_dir_all(&tmp);
}
