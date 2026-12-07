import { invoke } from "@tauri-apps/api/core";
import type {
  ActiveOverlaySession,
  AppUpdateCheckResult,
  AudioEnvironmentStatus,
  AutoStartStatus,
  ChatMessage,
  ClientPreferences,
  CreateWolInviteResult,
  DaemonCombinedStatusView,
  DeviceCard,
  DiagnosticExportResult,
  EngineTrayStatusView,
  FileUploadResponse,
  FsListResponse,
  HostIncomingSessionStatus,
  HostMuteStatusView,
  HostPairingStatusView,
  HostSetupOverview,
  ImportShareCodeResult,
  ImportWolInviteResult,
  IncomingFileReceived,
  InstallExecutionOutcome,
  MicPassthroughState,
  MoonlightRuntimeStatus,
  OneClickHostResult,
  PairLaunchInfo,
  ParsedInvitePreview,
  PickedFileInfo,
  PortableClientBundle,
  PreflightReport,
  RelayHealthResult,
  RelaySettings,
  RemoteTypeTextResponse,
  RestoreHostResult,
  ServiceInstallAction,
  ShortCodeClaimResult,
  ShortCodeDepositResult,
  SmartConnectResult,
  StreamHotkey,
  StreamLaunchConfig,
  SunshineDiffPreview,
  TailscalePingResult,
  TailscaleResumeOutcome,
  TailscaleStatus,
  TempInviteView,
  UpdateStateSnapshot,
  WolChannelRole,
  WolChannelUpsert,
  WolConfigView,
  WolReadinessReport,
  WolSelfTestResult,
  WolWakeResult,
} from "./types";

export function runPreflight(): Promise<PreflightReport> {
  return invoke<PreflightReport>("run_preflight");
}

export function previewSunshineConfDiff(
  syncRefreshRate: boolean,
  useNvenc: boolean,
): Promise<SunshineDiffPreview> {
  return invoke<SunshineDiffPreview>("preview_sunshine_conf_diff", {
    syncRefreshRate,
    useNvenc,
  });
}

export function exportPortableBundle(
  device: DeviceCard,
  tailscaleAuthKey: string | null,
  includeAccessPassword = true,
): Promise<PortableClientBundle> {
  return invoke<PortableClientBundle>("export_portable_bundle", {
    device,
    tailscaleAuthKey,
    includeAccessPassword,
  });
}

export function getSavedHostWanAuthKey(): Promise<string | null> {
  return invoke<string | null>("get_saved_host_wan_auth_key");
}

export function importAndPairShareCode(
  rawText: string,
  relayUrlOverride: string | null = null,
): Promise<ImportShareCodeResult> {
  return invoke<ImportShareCodeResult>("import_and_pair_share_code", {
    rawText,
    relayUrlOverride,
  });
}

export function getRelaySettings(): Promise<RelaySettings> {
  return invoke<RelaySettings>("get_relay_settings");
}

export function saveRelaySettings(
  relayUrl: string,
  ttlSecs: number | null = null,
): Promise<RelaySettings> {
  return invoke<RelaySettings>("save_relay_settings", { relayUrl, ttlSecs });
}

export function testRelayConnection(
  relayUrl: string | null = null,
): Promise<RelayHealthResult> {
  return invoke<RelayHealthResult>("test_relay_connection", { relayUrl });
}

export function publishShareShortCode(
  bundle: PortableClientBundle,
  relayUrlOverride: string | null = null,
): Promise<ShortCodeDepositResult> {
  return invoke<ShortCodeDepositResult>("publish_share_short_code", {
    bundle,
    relayUrlOverride,
  });
}

export function publishInviteShortCode(
  inviteCode: string,
  relayUrlOverride: string | null = null,
): Promise<ShortCodeDepositResult> {
  return invoke<ShortCodeDepositResult>("publish_invite_short_code", {
    inviteCode,
    relayUrlOverride,
  });
}

export function revokeRelayShortCode(
  slotId: string,
  relayUrlOverride: string | null = null,
): Promise<void> {
  return invoke<void>("revoke_relay_short_code", { slotId, relayUrlOverride });
}

export function claimRelayShortCode(
  code: string,
  relayUrlOverride: string | null = null,
): Promise<ShortCodeClaimResult> {
  return invoke<ShortCodeClaimResult>("claim_relay_short_code", {
    code,
    relayUrlOverride,
  });
}

export function startAuthKeyClipboardWatch(): Promise<void> {
  return invoke<void>("start_auth_key_clipboard_watch");
}

export function stopAuthKeyClipboardWatch(): Promise<void> {
  return invoke<void>("stop_auth_key_clipboard_watch");
}

export function setWindowTheme(dark: boolean): Promise<void> {
  return invoke<void>("set_window_theme", { dark });
}

export function loadSavedDevices(): Promise<DeviceCard[]> {
  return invoke<DeviceCard[]>("load_saved_devices");
}

export function saveDevices(cards: DeviceCard[]): Promise<void> {
  return invoke<void>("save_devices", { cards });
}

export function getMoonlightRuntimeStatus(): Promise<MoonlightRuntimeStatus> {
  return invoke<MoonlightRuntimeStatus>("get_moonlight_runtime_status");
}

export function installMoonlightOnline(): Promise<MoonlightRuntimeStatus> {
  return invoke<MoonlightRuntimeStatus>("install_moonlight_online");
}

export function installMoonlightFromLocalZip(
  zipPath: string,
  strictSha256 = true,
): Promise<MoonlightRuntimeStatus> {
  return invoke<MoonlightRuntimeStatus>("install_moonlight_from_local_zip", {
    zipPath,
    strictSha256,
  });
}

export function launchManagedStream(card: DeviceCard): Promise<StreamLaunchConfig> {
  return invoke<StreamLaunchConfig>("launch_managed_stream", { card });
}

export function smartConnectDevice(
  card: DeviceCard,
  accessPassword: string | null = null,
  askHostApproval = false,
): Promise<SmartConnectResult> {
  return invoke<SmartConnectResult>("smart_connect_device", {
    card,
    accessPassword,
    askHostApproval,
  });
}

export function getHostPairingStatus(): Promise<HostPairingStatusView> {
  return invoke<HostPairingStatusView>("get_host_pairing_status");
}

export function getHostSetupOverview(): Promise<HostSetupOverview> {
  return invoke<HostSetupOverview>("get_host_setup_overview");
}

export function oneClickEnableHost(options: {
  installTailscale: boolean;
  applyOptimalConfig: boolean;
  enableScopedRdp: boolean;
  takeoverExistingCreds: boolean;
  allowLanPairing?: boolean;
}): Promise<OneClickHostResult> {
  return invoke<OneClickHostResult>("one_click_enable_host", {
    installTailscale: options.installTailscale,
    applyOptimalConfig: options.applyOptimalConfig,
    enableScopedRdp: options.enableScopedRdp,
    takeoverExistingCreds: options.takeoverExistingCreds,
    allowLanPairing: options.allowLanPairing ?? true,
  });
}

export function autoInitSunshineNow(): Promise<HostPairingStatusView> {
  return invoke<HostPairingStatusView>("auto_init_sunshine_now");
}

export function launchTailscaleLogin(): Promise<void> {
  return invoke<void>("launch_tailscale_login");
}

export function exportDiagnosticsZip(): Promise<DiagnosticExportResult> {
  return invoke<DiagnosticExportResult>("export_diagnostics_zip");
}

export function revealFileInExplorer(path: string): Promise<void> {
  return invoke<void>("reveal_file_in_explorer", { path });
}

export function oneClickRestoreHost(options: {
  restoreSunshineConf: boolean;
  removeFirewallRules: boolean;
  clearLocalCredentials: boolean;
  stopSunshineService: boolean;
}): Promise<RestoreHostResult> {
  return invoke<RestoreHostResult>("one_click_restore_host", {
    restoreSunshineConf: options.restoreSunshineConf,
    removeFirewallRules: options.removeFirewallRules,
    clearLocalCredentials: options.clearLocalCredentials,
    stopSunshineService: options.stopSunshineService,
  });
}

export function bindSunshineCredentials(
  username: string,
  password: string,
): Promise<HostPairingStatusView> {
  return invoke<HostPairingStatusView>("bind_sunshine_credentials", {
    username,
    password,
  });
}

export function updateHostAccessPassword(
  accessPassword: string | null,
  allowPasswordPairing: boolean,
): Promise<HostPairingStatusView> {
  return invoke<HostPairingStatusView>("update_host_access_password", {
    accessPassword,
    allowPasswordPairing,
  });
}

export function setAllowLanPairing(allowLan: boolean): Promise<HostPairingStatusView> {
  return invoke<HostPairingStatusView>("set_allow_lan_pairing", { allowLan });
}

export function getReceivedFiles(): Promise<IncomingFileReceived[]> {
  return invoke<IncomingFileReceived[]>("get_received_files");
}

export function openReceivedFilesDir(): Promise<string> {
  return invoke<string>("open_received_files_dir");
}

export function decideIncomingPairRequest(
  requestId: string,
  approve: boolean,
): Promise<HostPairingStatusView> {
  return invoke<HostPairingStatusView>("decide_incoming_pair_request", {
    requestId,
    approve,
  });
}

export function allowPairingBridgeFirewall(allowLan?: boolean): Promise<void> {
  return invoke<void>("allow_pairing_bridge_firewall", {
    allowLan: allowLan ?? null,
  });
}

export function getHostIncomingSessionStatus(): Promise<HostIncomingSessionStatus> {
  return invoke<HostIncomingSessionStatus>("get_host_incoming_session_status");
}

export function disconnectIncomingHostSession(): Promise<HostIncomingSessionStatus> {
  return invoke<HostIncomingSessionStatus>("disconnect_incoming_host_session");
}

export function createTempInvite(options: {
  ttlMinutes: number;
  autoRevokeOnDisconnect: boolean;
  tailscaleAuthKey?: string | null;
}): Promise<TempInviteView> {
  return invoke<TempInviteView>("create_temp_invite", {
    ttlMinutes: options.ttlMinutes,
    autoRevokeOnDisconnect: options.autoRevokeOnDisconnect,
    tailscaleAuthKey: options.tailscaleAuthKey ?? null,
  });
}

export function getTempInviteStatus(): Promise<TempInviteView | null> {
  return invoke<TempInviteView | null>("get_temp_invite_status");
}

export function revokeTempInvite(): Promise<void> {
  return invoke<void>("revoke_temp_invite");
}

export function parseInviteCode(rawText: string): Promise<ParsedInvitePreview> {
  return invoke<ParsedInvitePreview>("parse_invite_code", { rawText });
}

export function connectWithTempInvite(
  rawText: string,
  preferWindowed: boolean,
): Promise<StreamLaunchConfig> {
  return invoke<StreamLaunchConfig>("connect_with_temp_invite", {
    rawText,
    preferWindowed,
  });
}

export function joinTailscaleWithAuthKey(authKey: string): Promise<TailscaleStatus> {
  return invoke<TailscaleStatus>("join_tailscale_with_auth_key", { authKey });
}

export function joinTailscaleFromInvite(rawText: string): Promise<TailscaleStatus> {
  return invoke<TailscaleStatus>("join_tailscale_from_invite", { rawText });
}

export function installTailscaleOnly(): Promise<TailscaleStatus> {
  return invoke<TailscaleStatus>("install_tailscale_only");
}

export function openExternalUrl(url: string): Promise<void> {
  return invoke<void>("open_external_url", { url });
}

export function encodePortableShareCode(bundle: PortableClientBundle): Promise<string> {
  return invoke<string>("encode_portable_share_code", { bundle });
}

export function decodePortableShareCode(rawText: string): Promise<PortableClientBundle> {
  return invoke<PortableClientBundle>("decode_portable_share_code", { rawText });
}

export function getEngineTrayStatus(): Promise<EngineTrayStatusView> {
  return invoke<EngineTrayStatusView>("get_engine_tray_status");
}

export function applySilentEngineMode(): Promise<string[]> {
  return invoke<string[]>("apply_silent_engine_mode");
}

export function pickLocalFileToSend(): Promise<PickedFileInfo | null> {
  return invoke<PickedFileInfo | null>("pick_local_file_to_send");
}

export function pickLocalFilesToSend(): Promise<PickedFileInfo[]> {
  return invoke<PickedFileInfo[]>("pick_local_files_to_send");
}

export function pickLocalFolderToSend(): Promise<PickedFileInfo | null> {
  return invoke<PickedFileInfo | null>("pick_local_folder_to_send");
}

export function inspectLocalPaths(paths: string[]): Promise<PickedFileInfo[]> {
  return invoke<PickedFileInfo[]>("inspect_local_paths", { paths });
}

export function getSavedPeerPasswordHosts(): Promise<string[]> {
  return invoke<string[]>("get_saved_peer_password_hosts");
}

export function clearSavedPeerPassword(hostIp: string): Promise<string[]> {
  return invoke<string[]>("clear_saved_peer_password", { hostIp });
}

export function sendFileToDevice(
  hostIp: string,
  accessPassword: string | null,
  localFilePath: string,
): Promise<FileUploadResponse> {
  return invoke<FileUploadResponse>("send_file_to_device", {
    hostIp,
    accessPassword,
    localFilePath,
  });
}

export function sendChatText(
  hostIp: string,
  accessPassword: string | null,
  text: string,
): Promise<ChatMessage> {
  return invoke<ChatMessage>("send_chat_text", {
    hostIp,
    accessPassword,
    text,
  });
}

export function getChatHistory(hostIp: string): Promise<ChatMessage[]> {
  return invoke<ChatMessage[]>("get_chat_history", { hostIp });
}

export function getAllChatHistories(): Promise<Record<string, ChatMessage[]>> {
  return invoke<Record<string, ChatMessage[]>>("get_all_chat_histories");
}

export function clearChatHistory(hostIp: string): Promise<void> {
  return invoke<void>("clear_chat_history", { hostIp });
}

export function stopActiveStream(): Promise<void> {
  return invoke<void>("stop_active_stream");
}

export function pairHostDevice(hostIp: string): Promise<PairLaunchInfo> {
  return invoke<PairLaunchInfo>("pair_host_device", { hostIp });
}

export function launchRdpFallback(hostIp: string): Promise<void> {
  return invoke<void>("launch_rdp_fallback", { hostIp });
}

export function pingDeviceLatency(hostIp: string): Promise<TailscalePingResult> {
  return invoke<TailscalePingResult>("ping_device_latency", { hostIp });
}

export function isStreamActive(): Promise<boolean> {
  return invoke<boolean>("is_stream_active");
}

export function negotiateCardLaunch(card: DeviceCard): Promise<StreamLaunchConfig> {
  return invoke<StreamLaunchConfig>("negotiate_card_launch", { card });
}

export function getTailscaleStatus(): Promise<TailscaleStatus> {
  return invoke<TailscaleStatus>("get_tailscale_status");
}

export function openOverlayPreview(card?: DeviceCard): Promise<void> {
  return invoke<void>("open_overlay_preview", { card: card ?? null });
}

export function closeOverlayPreview(): Promise<void> {
  return invoke<void>("close_overlay_preview");
}

export function triggerOverlayHotkey(hotkey: StreamHotkey): Promise<void> {
  return invoke<void>("trigger_overlay_hotkey", { hotkey });
}

export function setOverlayClickThrough(ignore: boolean): Promise<void> {
  return invoke<void>("set_overlay_click_through", { ignore });
}

export function setOverlayPinned(pinned: boolean): Promise<void> {
  return invoke<void>("set_overlay_pinned", { pinned });
}

export function getOverlaySessionState(): Promise<ActiveOverlaySession> {
  return invoke<ActiveOverlaySession>("get_overlay_session_state");
}

export function openOverlayVoiceInput(triggerWinH = true): Promise<void> {
  return invoke<void>("open_overlay_voice_input", { triggerWinH });
}

export function closeOverlayVoiceInput(): Promise<void> {
  return invoke<void>("close_overlay_voice_input");
}

export function triggerLocalVoiceTyping(): Promise<void> {
  return invoke<void>("trigger_local_voice_typing");
}

export function sendRemoteVoiceText(
  text: string,
  pressEnter = false,
  keepOpen = false,
): Promise<RemoteTypeTextResponse> {
  return invoke<RemoteTypeTextResponse>("send_remote_voice_text", {
    text,
    pressEnter,
    keepOpen,
  });
}

export function getRemoteMicState(): Promise<MicPassthroughState> {
  return invoke<MicPassthroughState>("get_remote_mic_state");
}

export function toggleRemoteMicPassthrough(enabled: boolean): Promise<MicPassthroughState> {
  return invoke<MicPassthroughState>("toggle_remote_mic_passthrough", { enabled });
}

export function getLocalAudioStatus(): Promise<AudioEnvironmentStatus> {
  return invoke<AudioEnvironmentStatus>("get_local_audio_status");
}

export function fixLocalAudioRouting(): Promise<string> {
  return invoke<string>("fix_local_audio_routing");
}

export function getClientPreferences(): Promise<ClientPreferences> {
  return invoke<ClientPreferences>("get_client_preferences");
}

export function setAutoEnableMicOnConnect(enabled: boolean): Promise<ClientPreferences> {
  return invoke<ClientPreferences>("set_auto_enable_mic_on_connect", { enabled });
}

export function setMinimizeToTrayOnClose(enabled: boolean): Promise<ClientPreferences> {
  return invoke<ClientPreferences>("set_minimize_to_tray_on_close", { enabled });
}

export function getWindowsAutostartStatus(): Promise<AutoStartStatus> {
  return invoke<AutoStartStatus>("get_windows_autostart_status");
}

export function setWindowsAutostart(
  enabled: boolean,
  startMinimized = true,
): Promise<AutoStartStatus> {
  return invoke<AutoStartStatus>("set_windows_autostart", { enabled, startMinimized });
}

export function resumeTailscaleUnattended(): Promise<TailscaleResumeOutcome> {
  return invoke<TailscaleResumeOutcome>("resume_tailscale_unattended");
}

export function quitFineDeskApp(): Promise<void> {
  return invoke<void>("quit_finedesk_app");
}

export function getHostMuteStatus(): Promise<HostMuteStatusView> {
  return invoke<HostMuteStatusView>("get_host_mute_status");
}

export function setHostAutoMute(
  enabled: boolean,
  sinkDeviceId: string | null = null,
): Promise<HostMuteStatusView> {
  return invoke<HostMuteStatusView>("set_host_auto_mute", { enabled, sinkDeviceId });
}

export function openWindowsSoundSettings(): Promise<void> {
  return invoke<void>("open_windows_sound_settings");
}

export function installVbcableVirtualMic(): Promise<string> {
  return invoke<string>("install_vbcable_virtual_mic");
}

export function fmListLocalDir(
  path: string | null = null,
  showHidden = false,
): Promise<FsListResponse> {
  return invoke<FsListResponse>("fm_list_local_dir", { path, showHidden });
}

export function fmCreateLocalDir(parentDir: string, folderName: string): Promise<string> {
  return invoke<string>("fm_create_local_dir", { parentDir, folderName });
}

export function fmListRemoteDir(
  hostIp: string,
  accessPassword: string | null = null,
  path: string | null = null,
  showHidden = false,
): Promise<FsListResponse> {
  return invoke<FsListResponse>("fm_list_remote_dir", {
    hostIp,
    accessPassword,
    path,
    showHidden,
  });
}

export function fmCreateRemoteDir(
  hostIp: string,
  accessPassword: string | null,
  parentDir: string,
  folderName: string,
): Promise<string> {
  return invoke<string>("fm_create_remote_dir", {
    hostIp,
    accessPassword,
    parentDir,
    folderName,
  });
}

export function fmUploadToRemoteDir(
  transferId: string,
  hostIp: string,
  accessPassword: string | null,
  localPath: string,
  remoteTargetDir: string,
  overwrite = false,
): Promise<FileUploadResponse> {
  return invoke<FileUploadResponse>("fm_upload_to_remote_dir", {
    transferId,
    hostIp,
    accessPassword,
    localPath,
    remoteTargetDir,
    overwrite,
  });
}

export function fmDownloadFromRemoteDir(
  transferId: string,
  hostIp: string,
  accessPassword: string | null,
  remotePath: string,
  localTargetDir: string,
  overwrite = false,
): Promise<FileUploadResponse> {
  return invoke<FileUploadResponse>("fm_download_from_remote_dir", {
    transferId,
    hostIp,
    accessPassword,
    remotePath,
    localTargetDir,
    overwrite,
  });
}

export function checkAppUpdate(): Promise<AppUpdateCheckResult> {
  return invoke<AppUpdateCheckResult>("check_app_update");
}

// R1: Session 0 Daemon Service
export function getDaemonServiceStatus(): Promise<DaemonCombinedStatusView> {
  return invoke<DaemonCombinedStatusView>("get_daemon_service_status");
}

export function setWindowsServiceDaemon(
  action: ServiceInstallAction,
): Promise<DaemonCombinedStatusView> {
  return invoke<DaemonCombinedStatusView>("set_windows_service_daemon", { action });
}

export function syncDaemonServiceConfig(): Promise<void> {
  return invoke<void>("sync_daemon_service_config");
}

// R2: Auto-Updater
export function getUpdateState(): Promise<UpdateStateSnapshot> {
  return invoke<UpdateStateSnapshot>("get_update_state");
}

export function checkAppUpdateV2(manual = true): Promise<UpdateStateSnapshot> {
  return invoke<UpdateStateSnapshot>("check_app_update_v2", { manual });
}

export function downloadAndInstallUpdate(): Promise<InstallExecutionOutcome> {
  return invoke<InstallExecutionOutcome>("download_and_install_update");
}

export function installReadyUpdate(): Promise<InstallExecutionOutcome> {
  return invoke<InstallExecutionOutcome>("install_ready_update");
}

export function dismissUpdatePush(
  version: string | null = null,
): Promise<UpdateStateSnapshot> {
  return invoke<UpdateStateSnapshot>("dismiss_update_push", { version });
}

// R3: Wake-on-LAN
export function getWolConfig(): Promise<WolConfigView> {
  return invoke<WolConfigView>("get_wol_config");
}

export function saveWolConfig(
  helperEnabled: boolean,
  helperPollIntervalSecs: number,
  channels: WolChannelUpsert[],
): Promise<WolConfigView> {
  return invoke<WolConfigView>("save_wol_config", {
    helperEnabled,
    helperPollIntervalSecs,
    channels,
  });
}

export function createWolChannelInvite(
  label: string,
  targetMacs: string[],
  relayUrlOverride: string | null = null,
  role: WolChannelRole | null = null,
): Promise<CreateWolInviteResult> {
  return invoke<CreateWolInviteResult>("create_wol_channel_invite", {
    label,
    targetMacs,
    relayUrlOverride,
    role,
  });
}

export function importWolChannelInvite(
  rawInvite: string,
  role: WolChannelRole | null = null,
  helperTargetMacs: string[] | null = null,
  lanSubnetCidr: string | null = null,
): Promise<ImportWolInviteResult> {
  return invoke<ImportWolInviteResult>("import_wol_channel_invite", {
    rawInvite,
    role,
    helperTargetMacs,
    lanSubnetCidr,
  });
}

export function runWolReadinessWizard(): Promise<WolReadinessReport> {
  return invoke<WolReadinessReport>("run_wol_readiness_wizard");
}

export function disableWindowsFastStartup(): Promise<WolReadinessReport> {
  return invoke<WolReadinessReport>("disable_windows_fast_startup");
}

export function wakeDeviceWol(params: {
  macAddress: string;
  targetName?: string | null;
  lanIp?: string | null;
  subnetMask?: string | null;
  wolBroadcastIp?: string | null;
  wolPort?: number | null;
  wolRelayEnabled?: boolean | null;
  wolChannelId?: string | null;
  forceRelay?: boolean | null;
}): Promise<WolWakeResult> {
  return invoke<WolWakeResult>("wake_device_wol", {
    macAddress: params.macAddress,
    targetName: params.targetName ?? null,
    lanIp: params.lanIp ?? null,
    subnetMask: params.subnetMask ?? null,
    wolBroadcastIp: params.wolBroadcastIp ?? null,
    wolPort: params.wolPort ?? null,
    wolRelayEnabled: params.wolRelayEnabled ?? null,
    wolChannelId: params.wolChannelId ?? null,
    forceRelay: params.forceRelay ?? null,
  });
}

export function testWolLocalMagicPacket(
  macAddress: string,
  port: number | null = null,
): Promise<WolSelfTestResult> {
  return invoke<WolSelfTestResult>("test_wol_local_magic_packet", {
    macAddress,
    port,
  });
}
