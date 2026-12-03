#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();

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
