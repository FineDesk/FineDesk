#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

fn parse_wol_role(raw: &str) -> finedesk_core::engines::wol::WolChannelRole {
    match raw.trim() {
        "helper_only" => finedesk_core::engines::wol::WolChannelRole::HelperOnly,
        "helper_and_controller" => finedesk_core::engines::wol::WolChannelRole::HelperAndController,
        _ => finedesk_core::engines::wol::WolChannelRole::ControllerOnly,
    }
}

fn daemon_wol_channels_to_entries(
    channels: &[finedesk_core::engines::daemon::DaemonWolChannelConfig],
) -> Vec<finedesk_core::engines::wol::WolChannelSecretEntry> {
    channels
        .iter()
        .map(|c| finedesk_core::engines::wol::WolChannelSecretEntry {
            channel_id: c.channel_id.clone(),
            label: c.label.clone(),
            secret_dpapi: c.wol_channel_secret.clone(),
            relay_url: c.relay_url.clone(),
            role: parse_wol_role(&c.role),
            lan_subnet_cidr: c.lan_subnet_cidr.clone(),
            helper_target_macs: c.helper_target_macs.clone(),
        })
        .collect()
}

struct ServiceBridgeRunner;

impl finedesk_core::engines::daemon::BridgeRunner for ServiceBridgeRunner {
    fn start_bridge(
        &self,
        config: finedesk_core::engines::daemon::DaemonConfigSnapshot,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<finedesk_core::engines::daemon::BridgeHandle, String>,
                > + Send
                + '_,
        >,
    > {
        Box::pin(async move {
            use std::net::{IpAddr, Ipv4Addr, SocketAddr};
            use std::sync::Arc;
            use finedesk_core::engines::pairing_bridge::{
                HostPairingConfig, PAIRING_BRIDGE_PORT, PairingBridgeState,
                run_pairing_bridge_listener_with_shutdown,
            };

            let host_name = if config.host_name.trim().is_empty() {
                std::env::var("COMPUTERNAME")
                    .or_else(|_| std::env::var("HOSTNAME"))
                    .unwrap_or_else(|_| "FineDesk-Host".to_string())
            } else {
                config.host_name.clone()
            };

            let pairing_cfg = HostPairingConfig {
                access_password: if config.access_password.trim().is_empty() {
                    finedesk_core::engines::pairing_bridge::generate_six_digit_password()
                } else {
                    config.access_password.clone()
                },
                sunshine_username: config.sunshine_username.clone(),
                sunshine_password: config.sunshine_password.clone(),
                allow_password_pairing: config.allow_password_pairing,
                allow_lan_pairing: config.allow_lan_pairing,
            };

            let bridge_state = Arc::new(PairingBridgeState::new(host_name, pairing_cfg));
            if let Some(dir) = config
                .receive_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Ok(mut g) = bridge_state.receive_dir.lock() {
                    *g = PathBuf::from(dir);
                }
            }
            bridge_state.set_wol_channels(daemon_wol_channels_to_entries(&config.wol_channels));

            let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
            let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), PAIRING_BRIDGE_PORT);
            let st_for_srv = bridge_state.clone();
            let join_handle = tokio::spawn(async move {
                let on_pair = Arc::new(|_req| {});
                let on_file = Arc::new(|_ev| {});
                let on_chat = Arc::new(|_msg| {});
                // Retry briefly if Tray UI just released :47995
                for attempt in 0..10u32 {
                    if *shutdown_rx.borrow() {
                        return;
                    }
                    let res = run_pairing_bridge_listener_with_shutdown(
                        bind_addr,
                        st_for_srv.clone(),
                        on_pair.clone(),
                        on_file.clone(),
                        on_chat.clone(),
                        shutdown_rx.clone(),
                    )
                    .await;
                    if res.is_ok() || *shutdown_rx.borrow() || attempt == 9 {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            });

            Ok(finedesk_core::engines::daemon::BridgeHandle::new(
                shutdown_tx,
                join_handle,
                Some(bind_addr),
            ))
        })
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Windows Session 0 SCM Service mode:
    // FineDesk.exe --service
    if args.iter().any(|a| a == "--service") {
        #[cfg(windows)]
        {
            let res = finedesk_core::platform::run_scm_service_dispatcher(|stop_rx| {
                let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                rt.block_on(async move {
                    use std::net::Ipv4Addr;
                    use std::sync::Arc;
                    use finedesk_core::engines::daemon::{
                        DaemonStoragePaths, DaemonSupervisorOptions, WindowsPidVerifier,
                        WindowsSystemGuardOps, load_daemon_config_snapshot, run_daemon_supervisor,
                    };
                    use finedesk_core::engines::wol::{
                        MAX_HELPER_POLL_INTERVAL_SECS, MIN_HELPER_POLL_INTERVAL_SECS,
                        WolLocalConfig, WolReplayCache, poll_wol_config_once,
                    };

                    let paths = DaemonStoragePaths::production();
                    let wol_paths = paths.clone();
                    let mut wol_stop = stop_rx.clone();
                    let wol_task = tokio::spawn(async move {
                        let mut replay_cache = WolReplayCache::default();
                        loop {
                            let cfg_opt = load_daemon_config_snapshot(&wol_paths).ok().flatten();
                            let mut sleep_secs = 20u64;
                            if let Some(cfg) = cfg_opt {
                                sleep_secs = cfg
                                    .wol_helper_poll_interval_secs
                                    .clamp(MIN_HELPER_POLL_INTERVAL_SECS, MAX_HELPER_POLL_INTERVAL_SECS);
                                if cfg.wol_helper_enabled && !cfg.wol_channels.is_empty() {
                                    let wol_cfg = WolLocalConfig {
                                        helper_enabled: true,
                                        helper_poll_interval_secs: sleep_secs,
                                        channels: daemon_wol_channels_to_entries(&cfg.wol_channels),
                                    };
                                    let (local_macs, local_lan_ips) = tokio::task::spawn_blocking(|| {
                                        let macs = finedesk_core::platform::detect_local_physical_macs();
                                        let ips: Vec<Ipv4Addr> =
                                            finedesk_core::platform::detect_local_lan_ipv4s()
                                                .into_iter()
                                                .filter_map(|s| s.parse::<Ipv4Addr>().ok())
                                                .collect();
                                        (macs, ips)
                                    })
                                    .await
                                    .unwrap_or_default();
                                    let outcome = poll_wol_config_once(
                                        &wol_cfg,
                                        &cfg.relay_url,
                                        &local_macs,
                                        &local_lan_ips,
                                        &mut replay_cache,
                                    )
                                    .await;
                                    if let Some(backoff) = outcome.rate_limited_backoff_secs {
                                        sleep_secs = sleep_secs.max(backoff);
                                    }
                                }
                            }
                            tokio::select! {
                                _ = tokio::time::sleep(std::time::Duration::from_secs(sleep_secs)) => {}
                                _ = wol_stop.changed() => {
                                    if *wol_stop.borrow() {
                                        break;
                                    }
                                }
                            }
                        }
                    });

                    let _ = run_daemon_supervisor(
                        paths,
                        DaemonSupervisorOptions::default(),
                        Arc::new(WindowsSystemGuardOps),
                        Arc::new(ServiceBridgeRunner),
                        Arc::new(WindowsPidVerifier),
                        stop_rx,
                        None,
                    )
                    .await;
                    wol_task.abort();
                });
            });
            std::process::exit(if res.is_ok() { 0 } else { 1 });
        }
        #[cfg(not(windows))]
        std::process::exit(2);
    }

    // Headless installer/uninstaller hook modes for FineDeskService (NSIS perMachine):
    // FineDesk.exe --install-service-silent / --uninstall-service-silent
    if args.iter().any(|a| a == "--install-service-silent") {
        #[cfg(windows)]
        {
            use finedesk_core::platform::windows::service_manager::{
                ServiceInstallAction, apply_service_action,
            };
            let ok = std::env::current_exe()
                .map_err(|e| e.to_string())
                .and_then(|exe| apply_service_action(ServiceInstallAction::InstallAndStart, &exe))
                .is_ok();
            std::process::exit(if ok { 0 } else { 1 });
        }
        #[cfg(not(windows))]
        std::process::exit(0);
    }
    if args.iter().any(|a| a == "--uninstall-service-silent") {
        #[cfg(windows)]
        {
            use finedesk_core::platform::windows::service_manager::{
                ServiceInstallAction, apply_service_action,
            };
            let ok = std::env::current_exe()
                .map_err(|e| e.to_string())
                .and_then(|exe| apply_service_action(ServiceInstallAction::Uninstall, &exe))
                .is_ok();
            std::process::exit(if ok { 0 } else { 1 });
        }
        #[cfg(not(windows))]
        std::process::exit(0);
    }

    // Headless elevated helper mode (ADR-002):
    // FineDesk.exe --elevated-apply "<plan.json>"
    if let Some(idx) = args.iter().position(|a| a == "--elevated-apply") {
        #[cfg(windows)]
        {
            if let Some(plan_arg) = args.get(idx + 1) {
                let res = finedesk_core::platform::windows::uac::execute_elevated_plan(
                    &PathBuf::from(plan_arg),
                );
                std::process::exit(if res.success { 0 } else { 1 });
            }
        }
        std::process::exit(2);
    }

    // Headless self-check CLI for automated testing / diagnostics:
    // FineDesk.exe --preflight-json
    if args.iter().any(|a| a == "--preflight-json") {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let report = rt.block_on(finedesk_core::engines::preflight::run_host_preflight());
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".into())
        );
        return;
    }

    // Headless sanitized diagnostics export CLI:
    // FineDesk.exe --export-diag-zip
    if args.iter().any(|a| a == "--export-diag-zip") {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let report = rt.block_on(finedesk_core::engines::preflight::run_host_preflight());
        let out_dir = finedesk_core::engines::diagnostics::default_diagnostics_output_dir();
        let ml_dir = finedesk_core::engines::installer::default_moonlight_runtime_dir();
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        let pairing_path = exe_dir.join("finedesk-data").join("host-pairing.json");
        let fw = finedesk_core::platform::probe_pairing_bridge_firewall_rule();
        match finedesk_core::engines::diagnostics::export_sanitized_diagnostics_zip(
            &out_dir,
            &report,
            &ml_dir,
            &pairing_path,
            fw,
            false,
        ) {
            Ok(res) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into())
                );
                std::process::exit(0);
            }
            Err(err) => {
                eprintln!("EXPORT_ERR: {err}");
                std::process::exit(1);
            }
        }
    }

    // Headless SHA256 check against locked upstream manifest:
    // FineDesk.exe --verify-moonlight-zip "<path.zip>"
    if let Some(idx) = args.iter().position(|a| a == "--verify-moonlight-zip") {
        if let Some(zip_arg) = args.get(idx + 1) {
            let comp = finedesk_core::engines::installer::load_moonlight_component()
                .expect("locked manifest");
            let expected = comp.sha256.expect("expected sha256");
            match finedesk_core::engines::installer::verify_file_sha256(
                &PathBuf::from(zip_arg),
                &expected,
            ) {
                Ok(hash) => {
                    println!("SHA256_OK: {hash}");
                    std::process::exit(0);
                }
                Err(err) => {
                    eprintln!("SHA256_ERR: {err}");
                    std::process::exit(1);
                }
            }
        }
        std::process::exit(2);
    }

    finedesk_app_lib::run();
}
