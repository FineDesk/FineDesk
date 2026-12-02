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
