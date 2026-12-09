use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;

use crate::model::PreflightReport;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticExportResult {
    pub zip_path: String,
    pub size_bytes: u64,
    pub included_files: Vec<String>,
    pub redacted_entries_count: usize,
}

/// Mask secret-bearing INI/conf key-value lines (Moonlight certificates, private keys,
/// Sunshine passwords/salts, Tailscale authkeys) while keeping all diagnostic settings readable.
pub fn sanitize_key_value_text(raw: &str) -> (String, usize) {
    const SENSITIVE_KEY_TOKENS: [&str; 13] = [
        "certificate",
        "servercert",
        "srvcert",
        "privatekey",
        "private_key",
        "key=",
        "password",
        "passphrase",
        "secret",
        "token",
        "authkey",
        "auth_key",
        "salt",
    ];

    let mut out = Vec::new();
    let mut redacted = 0usize;

    for line in raw.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();

        // Redact raw Tailscale auth keys anywhere in text
        if lower.contains("tskey-") {
            out.push("# [REDACTED: tskey-*]".to_string());
            redacted += 1;
            continue;
        }

        if let Some((lhs, _rhs)) = line.split_once('=') {
            let key_lower = lhs.trim().to_ascii_lowercase();
            let is_sensitive = SENSITIVE_KEY_TOKENS.iter().any(|tok| {
                if let Some(exact) = tok.strip_suffix('=') {
                    key_lower == exact || key_lower.ends_with(&format!("\\{exact}"))
                } else {
                    key_lower.contains(tok)
                }
            }) || key_lower == "uniqueid"
                || key_lower.ends_with("\\uniqueid");

            if is_sensitive {
                out.push(format!("{} = [REDACTED]", lhs.trim_end()));
                redacted += 1;
                continue;
            }
        }

        out.push(line.to_string());
    }

    let mut joined = out.join("\n");
    if !joined.ends_with('\n') {
        joined.push('\n');
    }
    (joined, redacted)
}

/// Sanitize a JSON text blob by recursively redacting sensitive keys (`password`, `secret`, `token`,
/// `auth_key`, `certificate`, `salt`, `access_password`, `sunshine_password`, `sunshine_username`).
pub fn sanitize_json_text(raw: &str) -> (String, usize) {
    let Ok(mut val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return sanitize_key_value_text(raw);
    };
    let mut redacted = 0usize;
    redact_json_value(&mut val, &mut redacted);
    let formatted = serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".into());
    (formatted, redacted)
}

fn redact_json_value(val: &mut serde_json::Value, redacted: &mut usize) {
    match val {
        serde_json::Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                let kl = k.to_ascii_lowercase();
                let is_bool_flag = matches!(v, serde_json::Value::Bool(_));
                if !is_bool_flag
                    && (kl.contains("password")
                        || kl.contains("secret")
                        || kl.contains("token")
                        || kl.contains("auth_key")
                        || kl.contains("authkey")
                        || kl.contains("salt")
                        || kl.contains("certificate")
                        || kl == "sunshine_username")
                {
                    if !v.is_null() {
                        let marker = if v
                            .as_str()
                            .is_some_and(|s| s.starts_with("dpapi:v1:") || s.starts_with("dpapi-lm:v1:"))
                        {
                            "[REDACTED_DPAPI_PROTECTED]"
                        } else {
                            "[REDACTED]"
                        };
                        *v = serde_json::Value::String(marker.to_string());
                        *redacted += 1;
                    }
                } else {
                    redact_json_value(v, redacted);
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr.iter_mut() {
                redact_json_value(item, redacted);
            }
        }
        serde_json::Value::String(s) => {
            if s.contains("tskey-") {
                *s = "[REDACTED_TSKEY]".to_string();
                *redacted += 1;
            }
        }
        _ => {}
    }
}

/// Read at most the trailing `max_bytes` of a potentially large log file, then scrub secrets.
pub fn read_sanitized_log_tail(path: &Path, max_bytes: usize) -> Option<(String, usize)> {
    let data = fs::read(path).ok()?;
    let slice = if data.len() > max_bytes {
        &data[data.len() - max_bytes..]
    } else {
        &data[..]
    };
    let text = String::from_utf8_lossy(slice);
    let (clean, count) = sanitize_key_value_text(&text);
    Some((clean, count))
}

/// Export a clean, privacy-sanitized ZIP diagnostic bundle under `output_dir`
/// (`FineDesk-Diag-<YYYYMMDD_HHMMSS>.zip`).
pub fn export_sanitized_diagnostics_zip(
    output_dir: &Path,
    report: &PreflightReport,
    moonlight_runtime_dir: &Path,
    host_pairing_path: &Path,
    firewall_47995_ready: bool,
    credentials_encrypted: bool,
) -> Result<DiagnosticExportResult, String> {
    fs::create_dir_all(output_dir).map_err(|e| format!("创建诊断导出目录失败: {e}"))?;

    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
    let zip_path = output_dir.join(format!("FineDesk-Diag-{stamp}.zip"));
    let file = File::create(&zip_path).map_err(|e| format!("创建诊断压缩包失败: {e}"))?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    let mut included = Vec::new();
    let mut total_redacted = 0usize;

    // 1. Human-readable summary.txt
    let summary = build_human_summary(report, firewall_47995_ready, credentials_encrypted);
    zip.start_file("summary.txt", opts)
        .map_err(|e| format!("写入 summary.txt 失败: {e}"))?;
    zip.write_all(summary.as_bytes())
        .map_err(|e| format!("写入 summary.txt 内容失败: {e}"))?;
    included.push("summary.txt".to_string());

    // 2. Full PreflightReport JSON (sanitized)
    if let Ok(raw_report) = serde_json::to_string_pretty(report) {
        let (clean, r) = sanitize_json_text(&raw_report);
        total_redacted += r;
        zip.start_file("preflight-report.json", opts)
            .map_err(|e| format!("写入 preflight-report.json 失败: {e}"))?;
        zip.write_all(clean.as_bytes())
            .map_err(|e| format!("写入 preflight-report.json 内容失败: {e}"))?;
        included.push("preflight-report.json".to_string());
    }

    // 3. Sanitized sunshine.conf + sunshine.log tail (if present)
    if let Some(conf_str) = report.profile.sunshine.real_config_path.as_deref() {
        let conf_path = Path::new(conf_str);
        if let Ok(raw_conf) = fs::read_to_string(conf_path) {
            let (clean, r) = sanitize_key_value_text(&raw_conf);
            total_redacted += r;
            zip.start_file("sunshine-sanitized.conf", opts)
                .map_err(|e| format!("写入 sunshine-sanitized.conf 失败: {e}"))?;
            zip.write_all(clean.as_bytes())
                .map_err(|e| format!("写入 sunshine-sanitized.conf 内容失败: {e}"))?;
            included.push("sunshine-sanitized.conf".to_string());
        }

        if let Some(cfg_dir) = conf_path.parent() {
            let log_path = cfg_dir.join("sunshine.log");
            if let Some((clean_log, r)) = read_sanitized_log_tail(&log_path, 128 * 1024) {
                total_redacted += r;
                zip.start_file("sunshine-tail.log", opts)
                    .map_err(|e| format!("写入 sunshine-tail.log 失败: {e}"))?;
                zip.write_all(clean_log.as_bytes())
                    .map_err(|e| format!("写入 sunshine-tail.log 内容失败: {e}"))?;
                included.push("sunshine-tail.log".to_string());
            }
        }
    }

    // 4. Sanitized Moonlight Portable INI (strips client/server certs & keys!)
    let moonlight_ini = moonlight_runtime_dir.join("Moonlight.ini");
    if let Ok(raw_ini) = fs::read_to_string(&moonlight_ini) {
        let (clean, r) = sanitize_key_value_text(&raw_ini);
        total_redacted += r;
        zip.start_file("moonlight-sanitized.ini", opts)
            .map_err(|e| format!("写入 moonlight-sanitized.ini 失败: {e}"))?;
        zip.write_all(clean.as_bytes())
            .map_err(|e| format!("写入 moonlight-sanitized.ini 内容失败: {e}"))?;
        included.push("moonlight-sanitized.ini".to_string());
    }

    // 5. Sanitized host-pairing.json (strips access_password & sunshine_password)
    if let Ok(raw_pairing) = fs::read_to_string(host_pairing_path) {
        let (clean, r) = sanitize_json_text(&raw_pairing);
        total_redacted += r;
        zip.start_file("host-pairing-sanitized.json", opts)
            .map_err(|e| format!("写入 host-pairing-sanitized.json 失败: {e}"))?;
        zip.write_all(clean.as_bytes())
            .map_err(|e| format!("写入 host-pairing-sanitized.json 内容失败: {e}"))?;
        included.push("host-pairing-sanitized.json".to_string());
    }

    zip.finish().map_err(|e| format!("封包诊断 ZIP 失败: {e}"))?;

    let size_bytes = fs::metadata(&zip_path).map(|m| m.len()).unwrap_or(0);
    Ok(DiagnosticExportResult {
        zip_path: zip_path.to_string_lossy().into_owned(),
        size_bytes,
        included_files: included,
        redacted_entries_count: total_redacted,
    })
}

fn build_human_summary(
    report: &PreflightReport,
    firewall_47995_ready: bool,
    credentials_encrypted: bool,
) -> String {
    let mut lines = vec![
        "FineDesk Sanitized Diagnostic Summary".to_string(),
        format!("Generated At : {}", report.generated_at),
        format!("Host / Arch  : {} ({})", report.profile.hostname, report.profile.os_arch),
        format!(
            "Recommended  : {} @ {}Hz",
            report.recommended_codec, report.recommended_client_fps
        ),
        format!(
            "Tailscale    : installed={}, state={}, ip={}",
            report.profile.tailscale.installed,
            report.profile.tailscale.backend_state,
            report
                .profile
                .tailscale
                .self_ipv4
                .as_deref()
                .unwrap_or("none")
        ),
        format!(
            "Host Engine  : installed={}, running={}, ports={:?}",
            report.profile.sunshine.installed,
            report.profile.sunshine.service_running,
            report.profile.sunshine.ports_open
        ),
        format!(
            "Security     : dpapi_encrypted={}, fw_47995_tailscale_only={}, rdp_fw_tailscale_only={}",
            credentials_encrypted,
            firewall_47995_ready,
            report.profile.rdp.scoped_firewall_rule_present
        ),
        format!(
            "Proxy Audit  : processes={:?}, fake_ip_hijack={}",
            report.profile.proxy.proxy_process_detected,
            report.profile.proxy.fake_ip_hijack_detected
        ),
        String::new(),
        "Checks:".to_string(),
    ];

    for item in &report.items {
        lines.push(format!(
            "  [{:?}] {} - {}",
            item.severity, item.title, item.summary
        ));
    }

    lines.push(String::new());
    lines.join("\n")
}

/// Default directory for exported diagnostic ZIPs right beside FineDesk executable (`finedesk-logs/`).
pub fn default_diagnostics_output_dir() -> PathBuf {
    let base = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("finedesk-logs")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        HostHardwareProfile, ProxyAuditStatus, RdpAuditStatus, SunshineServiceStatus,
        TailscaleStatus,
    };

    #[test]
    fn redacts_moonlight_certs_keys_and_tskeys() {
        let raw = "\
[General]
bitrate=60000
yuv444=true
certificate=@ByteArray(-----BEGIN CERTIFICATE-----SECRET_CERT)
key=@ByteArray(-----BEGIN PRIVATE KEY-----SUPER_SECRET_KEY)
[hosts]
1\\servercert=@ByteArray(HOST_CERT_DATA)
1\\uniqueid=abc12345
auth=tskey-auth-k999999-secret
";
        let (clean, count) = sanitize_key_value_text(raw);
        assert!(count >= 5);
        assert!(clean.contains("bitrate=60000"));
        assert!(clean.contains("yuv444=true"));
        assert!(!clean.contains("SECRET_CERT"));
        assert!(!clean.contains("SUPER_SECRET_KEY"));
        assert!(!clean.contains("HOST_CERT_DATA"));
        assert!(!clean.contains("tskey-auth-"));
        assert!(!clean.contains("abc12345"));
    }

    #[test]
    fn redacts_pairing_json_secrets_and_marks_dpapi() {
        let raw = r#"{
          "access_password": "889911",
          "sunshine_username": "finedesk",
          "sunshine_password": "dpapi:v1:deadbeef1234",
          "allow_password_pairing": true
        }"#;
        let (clean, count) = sanitize_json_text(raw);
        assert_eq!(count, 3);
        assert!(!clean.contains("889911"));
        assert!(!clean.contains("deadbeef1234"));
        assert!(clean.contains("[REDACTED_DPAPI_PROTECTED]"));
        assert!(clean.contains("\"allow_password_pairing\": true"));
    }

    #[test]
    fn redacts_wol_channel_secret_ipc_token_and_machine_dpapi() {
        let raw = r#"{
          "ipc_token": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
          "wol_channels": [
            {
              "channel_id": "abc123",
              "wol_channel_secret": "dpapi-lm:v1:cafebabe",
              "secret_dpapi": "dpapi:v1:feedface"
            }
          ]
        }"#;
        let (clean, count) = sanitize_json_text(raw);
        assert_eq!(count, 3);
        assert!(!clean.contains("0123456789abcdef"));
        assert!(!clean.contains("cafebabe"));
        assert!(!clean.contains("feedface"));
        assert!(clean.contains("[REDACTED_DPAPI_PROTECTED]"));
    }

    #[test]
    fn exports_valid_sanitized_zip_without_leaking_secrets() {
        let tmp = std::env::temp_dir().join(format!("finedesk_diag_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let ml_dir = tmp.join("moonlight");
        fs::create_dir_all(&ml_dir).unwrap();
        fs::write(
            ml_dir.join("Moonlight.ini"),
            "[General]\nyuv444=true\ncertificate=MY_PRIVATE_CERT_BYTES\nkey=MY_PRIVATE_KEY_BYTES\n",
        )
        .unwrap();

        let pairing_path = tmp.join("host-pairing.json");
        fs::write(
            &pairing_path,
            r#"{"access_password":"654321","sunshine_username":"admin","sunshine_password":"dpapi:v1:abcdef","allow_password_pairing":true}"#,
        )
        .unwrap();

        let report = PreflightReport {
            generated_at: "2026-12-03T14:55:00+08:00".into(),
            items: vec![],
            profile: HostHardwareProfile {
                os_arch: "x86_64".into(),
                hostname: "TEST-HOST".into(),
                gpus: vec![],
                displays: vec![],
                primary_max_refresh_hz: 120,
                sunshine: SunshineServiceStatus {
                    installed: false,
                    service_running: false,
                    service_binary_path: None,
                    real_config_path: None,
                    config_exists: false,
                    ports_open: vec![],
                    all_required_ports_open: false,
                },
                proxy: ProxyAuditStatus {
                    proxy_process_detected: vec![],
                    tailscale_dns_ip: None,
                    fake_ip_hijack_detected: false,
                    tun_route_hijack_detected: false,
                    tun_interface_ip: None,
                    recommended_rules_snippet: String::new(),
                },
                rdp: RdpAuditStatus {
                    enabled_in_registry: false,
                    port_3389_listening: false,
                    scoped_firewall_rule_present: false,
                    reboot_hint_needed: false,
                },
                tailscale: TailscaleStatus {
                    installed: true,
                    backend_state: "Running".into(),
                    self_ipv4: Some("100.64.0.1".into()),
                    self_hostname: Some("test-host".into()),
                    key_expiry: None,
                    peers: vec![],
                },
            },
            recommended_client_fps: 120,
            recommended_codec: "HEVC 4:4:4".into(),
            ready_for_host_mode: true,
        };

        let out_dir = tmp.join("out");
        let res = export_sanitized_diagnostics_zip(
            &out_dir,
            &report,
            &ml_dir,
            &pairing_path,
            true,
            true,
        )
        .unwrap();
        assert!(Path::new(&res.zip_path).is_file());
        assert!(res.redacted_entries_count >= 5);
        assert!(res.included_files.contains(&"summary.txt".to_string()));
        assert!(res.included_files.contains(&"moonlight-sanitized.ini".to_string()));
        assert!(res.included_files.contains(&"host-pairing-sanitized.json".to_string()));

        // Verify zip contents contain ZERO leaked secret strings
        let zf = File::open(&res.zip_path).unwrap();
        let mut archive = zip::ZipArchive::new(zf).unwrap();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).unwrap();
            let mut content = String::new();
            std::io::Read::read_to_string(&mut entry, &mut content).unwrap();
            assert!(!content.contains("MY_PRIVATE_CERT_BYTES"));
            assert!(!content.contains("MY_PRIVATE_KEY_BYTES"));
            assert!(!content.contains("654321"));
            assert!(!content.contains("dpapi:v1:abcdef"));
        }

        let _ = fs::remove_dir_all(&tmp);
    }
}
