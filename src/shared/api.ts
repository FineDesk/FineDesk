import { invoke } from "@tauri-apps/api/core";
import type {
  ActiveOverlaySession,
  DeviceCard,
  PortableClientBundle,
  PreflightReport,
  StreamHotkey,
  StreamLaunchConfig,
  SunshineDiffPreview,
  TailscaleStatus,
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
): Promise<PortableClientBundle> {
  return invoke<PortableClientBundle>("export_portable_bundle", {
    device,
    tailscaleAuthKey,
  });
}

export function loadSavedDevices(): Promise<DeviceCard[]> {
  return invoke<DeviceCard[]>("load_saved_devices");
}

export function saveDevices(cards: DeviceCard[]): Promise<void> {
  return invoke<void>("save_devices", { cards });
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

export function getOverlaySessionState(): Promise<ActiveOverlaySession> {
  return invoke<ActiveOverlaySession>("get_overlay_session_state");
}
