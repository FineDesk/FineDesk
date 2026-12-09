export type CheckSeverity = "pass" | "warn" | "fail";
export type GpuVendor = "nvidia" | "intel" | "amd" | "microsoft_basic" | "unknown";
export type VideoCodec = "h264" | "hevc" | "av1";
export type WindowMode = "fullscreen" | "borderless_fullscreen" | "windowed";
export type StreamHotkey =
  | "switch_monitor1"
  | "switch_monitor2"
  | "switch_monitor3"
  | "switch_monitor4"
  | "switch_monitor5"
  | "switch_monitor6"
  | "toggle_fullscreen"
  | "toggle_stats_overlay"
  | "quit_stream";

export interface GpuAdapterInfo {
  name: string;
  vendor: GpuVendor;
  vendor_id: number;
  device_id: number;
  dedicated_vram_mb: number;
  supports_nvenc: boolean;
  supports_hevc_444_decode: boolean;
  supports_av1_decode: boolean;
  capability_note: string;
}

export interface DisplayModeInfo {
  device_name: string;
  friendly_name: string;
  is_primary: boolean;
  current_width: number;
  current_height: number;
  current_refresh_hz: number;
  max_refresh_hz: number;
  max_refresh_at_1080p_hz: number | null;
  suspected_virtual_display: boolean;
}

export interface SunshineServiceStatus {
  installed: boolean;
  service_running: boolean;
  service_binary_path: string | null;
  real_config_path: string | null;
  config_exists: boolean;
  ports_open: number[];
  all_required_ports_open: boolean;
}

export interface ProxyAuditStatus {
  proxy_process_detected: string[];
  tailscale_dns_ip: string | null;
  fake_ip_hijack_detected: boolean;
  tun_route_hijack_detected?: boolean;
  tun_interface_ip?: string | null;
  recommended_rules_snippet: string;
}

export interface RdpAuditStatus {
  enabled_in_registry: boolean;
  port_3389_listening: boolean;
  scoped_firewall_rule_present: boolean;
  reboot_hint_needed: boolean;
}

export interface TailscalePeerSummary {
  host_name: string;
  dns_name: string;
  ipv4: string | null;
  online: boolean;
  connection_kind: string;
  relay_code: string | null;
  key_expiry: string | null;
}

export interface TailscaleStatus {
  installed: boolean;
  backend_state: string;
  self_ipv4: string | null;
  self_hostname: string | null;
  key_expiry: string | null;
  peers: TailscalePeerSummary[];
}

export interface HostHardwareProfile {
  os_arch: string;
  hostname: string;
  gpus: GpuAdapterInfo[];
  displays: DisplayModeInfo[];
  primary_max_refresh_hz: number;
  sunshine: SunshineServiceStatus;
  proxy: ProxyAuditStatus;
  rdp: RdpAuditStatus;
  tailscale: TailscaleStatus;
}

export interface PreflightItem {
  id: string;
  title: string;
  severity: CheckSeverity;
  summary: string;
  detail: string;
  remediation: string | null;
}

export interface PreflightReport {
  generated_at: string;
  items: PreflightItem[];
  profile: HostHardwareProfile;
  recommended_client_fps: number;
  recommended_codec: string;
  ready_for_host_mode: boolean;
}

export interface DeviceCard {
  id: string;
  name: string;
  tailscale_ip: string;
  app_name: string;
  host_max_refresh_hz: number;
  preferred_width: number;
  preferred_height: number;
  target_fps: number;
  bitrate_kbps: number;
  yuv444: boolean;
  rdp_fallback_enabled: boolean;
  prefer_windowed?: boolean;
  mac_address?: string | null;
  lan_ip?: string | null;
  subnet_mask?: string | null;
  wol_broadcast_ip?: string | null;
  wol_port?: number | null;
  wol_relay_enabled?: boolean;
  wol_channel_id?: string | null;
}

export interface StreamLaunchConfig {
  host: string;
  app: string;
  width: number;
  height: number;
  fps: number;
  bitrate_kbps: number;
  video_codec: VideoCodec;
  yuv444: boolean;
  force_hardware_decode: boolean;
  window_mode: WindowMode;
  game_opts: boolean;
  absolute_mouse: boolean;
  capture_sys_keys_fullscreen: boolean;
  vsync: boolean;
  frame_pacing: boolean;
  packet_size?: number | null;
  adjustments_notes: string[];
}

export interface SunshineDiffPreview {
  target_path: string;
  merged_content: string;
  diff_lines: string[];
}

export interface PortableClientBundle {
  schema_version: number;
  exported_at: string;
  device: DeviceCard;
  stream_config: StreamLaunchConfig;
  tailscale_auth_key: string | null;
  access_password?: string | null;
  lan_ips?: string[];
  wol_channel_id?: string | null;
  wol_channel_secret?: string | null;
  security_warning: string;
}

export interface ImportShareCodeResult {
  device: DeviceCard;
  joined_wan: boolean;
  wan_ip: string | null;
  paired: boolean;
  password_saved: boolean;
  local_host_enabled?: boolean;
  local_host_note?: string | null;
  message: string;
}

export interface MoonlightRuntimeStatus {
  ready: boolean;
  runtime_dir: string;
  exe_path: string | null;
  portable_dat_present: boolean;
  locked_version: string;
  locked_size_mb: number;
  detected_local_archive: string | null;
}

export interface DownloadProgressEvent {
  downloaded_bytes: number;
  total_bytes: number | null;
  stage: string;
}

export interface PairLaunchInfo {
  host: string;
  pin: string;
}

export interface TailscalePingResult {
  reachable: boolean;
  connection_kind: string;
  latency_ms: number | null;
  detail: string;
}

export interface StreamStateEvent {
  streaming: boolean;
  host_name: string | null;
  host_ip: string | null;
}

export interface IncomingPairApproval {
  request_id: string;
  client_name: string;
  client_ip: string;
  pin: string;
  status: string;
  error: string | null;
}

export type SunshineAuthState = "unreachable" | "uninitialized" | "configured";

export type FirewallScope = "none" | "tailscale_only" | "tailscale_and_lan";

export interface HostPairingStatusView {
  access_password: string;
  allow_password_pairing: boolean;
  allow_lan_pairing: boolean;
  sunshine_bound: boolean;
  sunshine_username: string | null;
  credentials_encrypted: boolean;
  sunshine_auth_state: SunshineAuthState;
  firewall_rule_present: boolean;
  firewall_scope: FirewallScope;
  lan_ipv4_addresses: string[];
  received_files_dir: string;
  bridge_listen_ip: string | null;
  bridge_port: number;
  pending_requests: IncomingPairApproval[];
}

export interface HostInstallerAvailability {
  sunshine_version: string;
  sunshine_size_mb: number;
  sunshine_local_msi: string | null;
  tailscale_version: string;
  tailscale_size_mb: number;
  tailscale_local_msi: string | null;
}

export interface HostSetupOverview {
  sunshine_installed: boolean;
  sunshine_running: boolean;
  sunshine_ports_ready: boolean;
  sunshine_auth_state: SunshineAuthState;
  sunshine_bound: boolean;
  credentials_encrypted: boolean;
  config_diff_count: number;
  tailscale_installed: boolean;
  tailscale_running: boolean;
  tailscale_ipv4: string | null;
  lan_ipv4_addresses: string[];
  allow_lan_pairing: boolean;
  pairing_bridge_fw_ready: boolean;
  pairing_bridge_fw_scope: FirewallScope;
  rdp_scoped_fw_ready: boolean;
  installers: HostInstallerAvailability;
  needs_uac_for_enable: boolean;
}

export interface IncomingFileReceived {
  file_name: string;
  saved_path: string;
  size_bytes: number;
  sha256: string;
  sender_name: string;
  sender_ip: string;
  received_at: string;
  is_folder?: boolean;
  item_count?: number;
}

export interface FileUploadResponse {
  status: string;
  saved_path: string | null;
  file_name: string | null;
  size_bytes: number;
  sha256: string | null;
  message: string;
  is_folder?: boolean;
  item_count?: number;
}

export interface FileTransferProgress {
  file_name: string;
  sent_bytes: number;
  total_bytes: number;
  speed_mbps: number;
  stage: string; // "packing" | "hashing" | "uploading" | "verifying" | "done"
}

export interface PickedFileInfo {
  path: string;
  file_name: string;
  size_bytes: number;
  is_folder: boolean;
  item_count: number;
}

export interface ChatMessage {
  id: string;
  peer_ip: string;
  sender_name: string;
  direction: "outgoing" | "incoming" | string;
  kind: "text" | "file" | "folder" | string;
  text: string;
  file_name: string | null;
  file_path: string | null;
  size_bytes: number | null;
  item_count: number | null;
  timestamp: string;
  created_at_ms: number;
}

export interface HostSetupProgressEvent {
  stage: string;
  message: string;
  percent: number;
}

export interface OneClickHostResult {
  success: boolean;
  logs: string[];
  backup_path: string | null;
  pairing_status: HostPairingStatusView;
  needs_tailscale_login: boolean;
}

export type SmartConnectResult =
  | { outcome: "connected"; config: StreamLaunchConfig }
  | {
      outcome: "needs_pairing";
      bridge_online: boolean;
      bridge_sunshine_bound: boolean;
      allow_password_pairing: boolean;
    }
  | { outcome: "manual_pin_fallback"; pin: string; reason: string };

export interface DiagnosticExportResult {
  zip_path: string;
  size_bytes: number;
  included_files: string[];
  redacted_entries_count: number;
}

export interface RestoreHostResult {
  success: boolean;
  logs: string[];
  restored_from_bak: string | null;
  pairing_status: HostPairingStatusView;
}

export interface HostIncomingSessionStatus {
  active_streaming: boolean;
  app_running_or_paused: boolean;
  current_app_id: string | null;
  can_disconnect: boolean;
}

export interface TempInviteView {
  invite_id: string;
  temp_password: string;
  invite_code: string;
  share_text: string;
  candidate_ips: string[];
  created_at_unix: number;
  expires_at_unix: number;
  auto_revoke_on_disconnect: boolean;
  status: "waiting" | "paired" | "active" | string;
  guest_name: string | null;
  guest_ip: string | null;
  includes_tailscale_auth_key: boolean;
}

export interface ParsedInvitePreview {
  invite_id: string;
  host_name: string;
  candidate_ips: string[];
  best_ip: string | null;
  best_connection_kind: "lan_direct" | "tailscale" | string | null;
  expires_at_unix: number;
  is_expired: boolean;
  host_max_refresh_hz: number;
  has_tailscale_auth_key: boolean;
  tailscale_installed: boolean;
  tailscale_running: boolean;
  needs_tailscale_join: boolean;
}

export interface ActiveOverlaySession {
  host_name: string;
  host_ip: string;
  connection_kind: string;
  latency_ms: number | null;
  resolution_label: string;
  fps: number;
  bitrate_mbps: number;
  video_codec_label: string;
  pixel_aligned: boolean;
  is_windowed: boolean;
  is_preview_mode: boolean;
  remote_display_count?: number;
}

export interface EngineTrayStatusView {
  sunshine_installed: boolean;
  sunshine_tray_hidden: boolean;
  tailscale_installed: boolean;
  tailscale_tray_hidden: boolean;
  all_hidden: boolean;
}

export type RelayPayloadKind = "share" | "invite" | "wol_wake";

export interface RelaySettings {
  relay_url: string;
  ttl_secs: number;
}

export interface ShortCodeDepositResult {
  code: string;
  formatted_code: string;
  slot_id: string;
  kind: RelayPayloadKind;
  relay_url: string;
  expires_at_unix: number;
  ttl_secs: number;
}

export interface ShortCodeClaimResult {
  kind: RelayPayloadKind;
  payload: string;
  created_at_unix: number;
}

export interface RelayHealthResult {
  reachable: boolean;
  relay_url: string;
  latency_ms: number;
  version: number | null;
  detail: string;
}

export interface CapturedAuthKeyEvent {
  auth_key: string;
  key_preview: string;
  host_tailscale_online: boolean;
  host_tailscale_ipv4: string | null;
}

export interface RemoteTypeTextResponse {
  status: string;
  injected_chars: number;
  message: string;
}

export interface AudioEnvironmentStatus {
  default_playback_name: string | null;
  playback_hijacked_by: string | null;
  default_capture_name: string | null;
  virtual_mic_render_name: string | null;
  virtual_mic_capture_name: string | null;
  virtual_mic_ready: boolean;
  default_mic_is_virtual: boolean;
}

export interface MicPassthroughState {
  active: boolean;
  level: number;
  error: string | null;
}

export interface ClientPreferences {
  auto_enable_mic_on_connect: boolean;
  minimize_to_tray_on_close: boolean;
  windows_autostart_opt_out?: boolean;
  dismissed_update_version?: string | null;
}

export interface AutoStartStatus {
  enabled: boolean;
  matches_current_exe: boolean;
  starts_minimized: boolean;
  blocked_by_task_manager?: boolean;
  running_from_temp_dir?: boolean;
  registered_command: string | null;
  current_exe_path: string;
  service_installed?: boolean;
  service_running?: boolean;
  service_start_auto?: boolean;
  service_matches_current_exe?: boolean;
  service_binary_path?: string | null;
  autostart_mode?:
    | "service_and_tray"
    | "service_only"
    | "tray_only"
    | "disabled"
    | string;
}

export interface TailscaleResumeOutcome {
  attempted: boolean;
  resumed: boolean;
  unattended_applied: boolean;
  needs_login: boolean;
  detail: string;
  status: TailscaleStatus;
}

export interface PlaybackSinkCandidate {
  device_id: string;
  friendly_name: string;
  is_default: boolean;
  category:
    | "recommended_virtual"
    | "recommended_digital"
    | "candidate_monitor"
    | "other_playback"
    | "blocked_loopback"
    | "blocked_hijack"
    | string;
  safe_for_mute_sink: boolean;
  recommended: boolean;
  reason: string;
}

export interface HostMuteStatusView {
  sunshine_installed: boolean;
  sunshine_running: boolean;
  sunshine_bound: boolean;
  enabled: boolean;
  active_mode: "virtual_sink" | "steam_auto" | "disabled" | "invalid_sink" | string;
  steam_speakers_present: boolean;
  configured_virtual_sink: string | null;
  configured_sink_name: string | null;
  configured_sink_unsafe: boolean;
  recommended_sink_id: string | null;
  recommended_sink_name: string | null;
  candidates: PlaybackSinkCandidate[];
}

export interface FsQuickPath {
  label: string;
  path: string;
  kind: "computer" | "desktop" | "downloads" | "documents" | "received" | "drive" | string;
  free_bytes: number | null;
  total_bytes: number | null;
}

export interface FsEntry {
  name: string;
  path: string;
  is_dir: boolean;
  is_drive: boolean;
  is_hidden: boolean;
  size_bytes: number;
  free_bytes: number | null;
  file_type: string;
  modified_unix_ms: number;
  modified_display: string;
}

export interface FsListResponse {
  host_name: string;
  current_path: string;
  parent_path: string | null;
  default_path: string;
  quick_paths: FsQuickPath[];
  entries: FsEntry[];
}

export interface FileManagerTransferProgress {
  transfer_id: string;
  direction: "upload" | "download" | string;
  file_name: string;
  sent_bytes: number;
  total_bytes: number;
  speed_mbps: number;
  stage:
    | "packing"
    | "hashing"
    | "uploading"
    | "remote_preparing"
    | "downloading"
    | "verifying"
    | "done"
    | string;
}

export interface AppUpdateCheckResult {
  current_version: string;
  latest_version: string | null;
  update_available: boolean;
  release_url: string;
  release_notes: string | null;
  published_at: string | null;
  status: "up_to_date" | "update_available" | "not_published_yet" | "offline" | string;
  detail: string;
}

// R1: Session 0 Daemon Service & Tray Takeover
export type ServiceInstallAction =
  | "install_and_start"
  | "start"
  | "stop"
  | "uninstall"
  | "repair";

export interface WindowsServiceProbe {
  service_name: string;
  installed: boolean;
  running: boolean;
  current_state:
    | "running"
    | "stopped"
    | "start_pending"
    | "stop_pending"
    | "not_installed"
    | "unknown"
    | string;
  start_type_auto: boolean;
  binary_path: string | null;
  matches_current_exe: boolean;
}

export interface DaemonRuntimeStatus {
  daemon_running: boolean;
  session_mode: string;
  started_at_unix: number;
  bridge_owner: "daemon" | "tray_ui" | "stopped" | string;
  tray_ui_pid: number | null;
  last_heartbeat_unix: number | null;
  sunshine_guard_ok: boolean;
  sunshine_guard_detail: string;
  tailscale_guard_ok: boolean;
  tailscale_guard_detail: string;
  wol_helper_active: boolean;
  prelogin_events: string[];
}

export interface DaemonCombinedStatusView {
  service: WindowsServiceProbe;
  autostart: AutoStartStatus;
  daemon_ipc_reachable: boolean;
  daemon_runtime: DaemonRuntimeStatus | null;
  bridge_owner: "daemon" | "tray_ui" | "standalone_tray" | "offline" | string;
  tray_bridge_listening: boolean;
  prelogin_guard_summary: string;
}

// R2: Push Update, latest.json Fallback, SHA-256 Verification & One-Click Upgrade
export type UpdateStage =
  | "idle"
  | "checking"
  | "up_to_date"
  | "available"
  | "downloading"
  | "verifying"
  | "ready_to_install"
  | "installing"
  | "error";

export interface UpdatePackageSpec {
  installer_url: string;
  mirror_urls: string[];
  sha256: string;
  size_bytes: number;
  installer_kind: "nsis_exe" | "msi" | "portable_zip" | string;
  silent_args: string[];
  file_name?: string | null;
}

export interface UpdateStateSnapshot {
  stage: UpdateStage;
  current_version: string;
  latest_version: string | null;
  update_available: boolean;
  mandatory: boolean;
  source: "github_release" | "accelerated_manifest" | string | null;
  release_url: string;
  release_notes: string | null;
  published_at: string | null;
  package: UpdatePackageSpec | null;
  is_portable: boolean;
  requires_service_stop: boolean;
  one_click_supported: boolean;
  downloaded_bytes: number;
  total_bytes: number | null;
  verified_installer_path: string | null;
  verified_sha256: string | null;
  detail: string;
  error: string | null;
  badge_visible: boolean;
  popup_visible: boolean;
  dismissed_version: string | null;
  checked_at_unix: number | null;
}

export type InstallExecutionMode =
  | "direct_silent_exit"
  | "elevated_service_update_exit"
  | "portable_staged_manual_replace";

export interface InstallExecutionOutcome {
  mode: InstallExecutionMode;
  should_exit_app: boolean;
  staging_path: string | null;
  message: string;
}

// R3: LAN + Cross-Network Relay WoL & BIOS/NIC Wizard
export type WolChannelRole =
  | "controller_only"
  | "helper_only"
  | "helper_and_controller";

export type WolStepStatus = "pass" | "warn" | "fail";

export interface WolReadinessStep {
  id: string;
  title: string;
  status: WolStepStatus;
  summary: string;
  detail: string;
  action_hint: string | null;
  can_autofix_fast_startup: boolean;
}

export interface WolReadinessReport {
  overall_status: WolStepStatus;
  primary_mac: string | null;
  primary_ipv4: string | null;
  primary_subnet_mask: string | null;
  primary_broadcast_ip: string | null;
  adapter_name: string | null;
  fast_startup_enabled: boolean | null;
  steps: WolReadinessStep[];
}

export interface WolChannelView {
  channel_id: string;
  label: string;
  has_secret: boolean;
  relay_url: string | null;
  role: WolChannelRole;
  lan_subnet_cidr: string | null;
  helper_target_macs: string[];
}

export interface WolConfigView {
  helper_enabled: boolean;
  helper_poll_interval_secs: number;
  channels: WolChannelView[];
  local_macs: string[];
  local_lan_ips: string[];
}

export interface WolChannelUpsert {
  channel_id: string;
  label: string;
  secret?: string | null;
  relay_url?: string | null;
  role: WolChannelRole;
  lan_subnet_cidr?: string | null;
  helper_target_macs: string[];
}

export interface CreateWolInviteResult {
  channel_id: string;
  invite_code: string;
  relay_url: string | null;
  target_macs: string[];
  config: WolConfigView;
}

export interface ImportWolInviteResult {
  channel_id: string;
  label: string;
  relay_url: string | null;
  target_macs: string[];
  config: WolConfigView;
}

export interface WolSelfTestResult {
  verified_102_bytes: boolean;
  received_port: number;
  target_mac: string;
  detail: string;
}

export type WolSendStatus =
  | "lan_direct_sent"
  | "relay_queued"
  | "already_queued"
  | "skipped";

export interface WolWakeResult {
  status: WolSendStatus;
  target_mac: string;
  slot_id: string | null;
  destinations: string[];
  message: string;
}
