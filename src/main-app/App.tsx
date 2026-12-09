import { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import ChatDrawer from "./ChatDrawer";
import DualPaneFileManager from "./DualPaneFileManager";
import { HostInviteModal } from "./TempInviteModals";
import { UnifiedAddComputerModal } from "./UnifiedAddComputerModal";
import { WanOnboardingModal } from "./WanOnboardingModal";
import { DaemonServiceCard } from "./DaemonServiceCard";
import { UpdateBadge, UpdateModal } from "./UpdateModal";
import { WolWizardModal } from "./WolWizardModal";
import {
  AlertTriangle,
  AppWindow,
  ArrowLeft,
  Check,
  CheckCircle2,
  Clock,
  CloudDownload,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  FileCheck2,
  FileUp,
  Folder,
  FolderArchive,
  FolderOpen,
  FolderUp,
  Hash,
  KeyRound,
  Laptop,
  Lock,
  Maximize2,
  MessageSquare,
  Mic,
  Monitor,
  Moon,
  MoreHorizontal,
  Network,
  Pencil,
  Play,
  Plus,
  Power,
  Radio,
  RefreshCw,
  RotateCcw,
  Send,
  Server,
  Settings2,
  Share2,
  Shield,
  ShieldAlert,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Sun,
  TerminalSquare,
  Trash2,
  UserCheck,
  UserPlus,
  VolumeX,
  X,
  XCircle,
} from "lucide-react";
import {
  allowPairingBridgeFirewall,
  applySilentEngineMode,
  bindSunshineCredentials,
  checkAppUpdateV2,
  clearSavedPeerPassword,
  closeOverlayPreview,
  decideIncomingPairRequest,
  disconnectIncomingHostSession,
  dismissUpdatePush,
  downloadAndInstallUpdate,
  encodePortableShareCode,
  exportDiagnosticsZip,
  exportPortableBundle,
  fixLocalAudioRouting,
  getAllChatHistories,
  getClientPreferences,
  getEngineTrayStatus,
  getHostIncomingSessionStatus,
  getHostMuteStatus,
  getHostPairingStatus,
  getHostSetupOverview,
  getLocalAudioStatus,
  getMoonlightRuntimeStatus,
  getReceivedFiles,
  getRelaySettings,
  getSavedHostWanAuthKey,
  getSavedPeerPasswordHosts,
  getTempInviteStatus,
  getUpdateState,
  getWindowsAutostartStatus,
  inspectLocalPaths,
  installMoonlightFromLocalZip,
  installMoonlightOnline,
  installReadyUpdate,
  installVbcableVirtualMic,
  isStreamActive,
  joinTailscaleWithAuthKey,
  launchRdpFallback,
  loadSavedDevices,
  oneClickEnableHost,
  oneClickRestoreHost,
  openExternalUrl,
  openOverlayPreview,
  openReceivedFilesDir,
  openWindowsSoundSettings,
  pairHostDevice,
  pickLocalFilesToSend,
  pickLocalFolderToSend,
  pingDeviceLatency,
  previewSunshineConfDiff,
  publishShareShortCode,
  quitFineDeskApp,
  resumeTailscaleUnattended,
  revealFileInExplorer,
  revokeRelayShortCode,
  revokeTempInvite,
  runPreflight,
  saveDevices,
  saveRelaySettings,
  sendFileToDevice,
  setAllowLanPairing,
  setAutoEnableMicOnConnect,
  setHostAutoMute,
  setMinimizeToTrayOnClose,
  setWindowTheme,
  setWindowsAutostart,
  smartConnectDevice,
  startAuthKeyClipboardWatch,
  stopActiveStream,
  stopAuthKeyClipboardWatch,
  syncDaemonServiceConfig,
  testRelayConnection,
  updateHostAccessPassword,
  wakeDeviceWol,
} from "../shared/api";
import type {
  AudioEnvironmentStatus,
  AutoStartStatus,
  CapturedAuthKeyEvent,
  ChatMessage,
  CheckSeverity,
  DeviceCard,
  DiagnosticExportResult,
  DownloadProgressEvent,
  EngineTrayStatusView,
  FileTransferProgress,
  FileUploadResponse,
  HostIncomingSessionStatus,
  HostMuteStatusView,
  HostPairingStatusView,
  HostSetupOverview,
  HostSetupProgressEvent,
  IncomingFileReceived,
  IncomingPairApproval,
  MoonlightRuntimeStatus,
  OneClickHostResult,
  PairLaunchInfo,
  PickedFileInfo,
  PortableClientBundle,
  PreflightReport,
  RelayHealthResult,
  RelaySettings,
  RestoreHostResult,
  ShortCodeDepositResult,
  StreamStateEvent,
  SunshineDiffPreview,
  TailscalePeerSummary,
  TailscalePingResult,
  TailscaleResumeOutcome,
  TempInviteView,
  UpdateStateSnapshot,
  WolWakeResult,
} from "../shared/types";

type PageView = "home" | "diagnostics";
type QualityPreset = "smooth" | "office" | "ultra";

const QUALITY_PRESETS: Record<
  QualityPreset,
  {
    label: string;
    bitrateKbps: number;
    yuv444: boolean;
    maxFps: number | null;
    desc: string;
    tooltip: string;
  }
> = {
  smooth: {
    label: "流畅",
    bitrateKbps: 15000,
    yuv444: false,
    maxFps: 60,
    desc: "15-18M · 4:2:0 · 60Hz（弱网/热点省流）",
    tooltip: "流畅档：15-18 Mbps · 4:2:0 · 限 60Hz（带宽直降 75%，手机热点与弱网专用）",
  },
  office: {
    label: "超清",
    bitrateKbps: 35000,
    yuv444: true,
    maxFps: null,
    desc: "智能动态码率 · 4:4:4 · 文字锐利 1:1（推荐）",
    tooltip:
      "超清智能档：跨网按分辨率限幅（1080P 25M / 2K 35M / 4K 40M）不卡顿；局域网直连自动升至极致（60M/90M/120M）",
  },
  ultra: {
    label: "极致",
    bitrateKbps: 90000,
    yuv444: true,
    maxFps: null,
    desc: "局域网 60/90/120M · 跨网 45/60/80M · 4:4:4",
    tooltip:
      "极致档：按分辨率与网络动态拉满（局域网 1080P 60M / 2K 90M / 4K 120M；跨网 45M / 60M / 80M）",
  },
};

function presetFromCard(card: DeviceCard): QualityPreset {
  if (!card.yuv444 || card.bitrate_kbps <= 25000) return "smooth";
  if (card.bitrate_kbps >= 75000) return "ultra";
  return "office";
}

function isPrivateLanIpv4(ip: string): boolean {
  const parts = ip.trim().split(".").map(Number);
  if (parts.length !== 4 || parts.some((n) => Number.isNaN(n) || n < 0 || n > 255)) {
    return false;
  }
  return (
    parts[0] === 10 ||
    parts[0] === 127 ||
    (parts[0] === 172 && parts[1] >= 16 && parts[1] <= 31) ||
    (parts[0] === 192 && parts[1] === 168)
  );
}

function classifyResolutionBucket(width: number, height: number): {
  bucket: "1080p" | "2k" | "4k";
  label: "1080P" | "2K" | "4K";
} {
  const pixels = width * height;
  if (pixels <= 2_500_000) return { bucket: "1080p", label: "1080P" };
  if (pixels <= 5_000_000) return { bucket: "2k", label: "2K" };
  return { bucket: "4k", label: "4K" };
}

function computeAdaptiveQualityDisplay(
  preset: QualityPreset,
  isLanHighSpeed: boolean,
  localWidth: number,
  localHeight: number,
): {
  effectivePreset: QualityPreset;
  bitrateMbps: number;
  desc: string;
  autoLanUpgraded: boolean;
} {
  const { bucket, label: resLabel } = classifyResolutionBucket(localWidth, localHeight);
  if (isLanHighSpeed) {
    if (preset === "smooth") {
      return {
        effectivePreset: "smooth",
        bitrateMbps: 18,
        desc: `${resLabel} · 局域网流畅 18M · 60Hz`,
        autoLanUpgraded: false,
      };
    }
    const mbps = bucket === "1080p" ? 60 : bucket === "2k" ? 90 : 120;
    return {
      effectivePreset: "ultra",
      bitrateMbps: mbps,
      desc: `${resLabel} · 局域网极致 ${mbps}M · 4:4:4`,
      autoLanUpgraded: preset === "office",
    };
  }

  if (preset === "smooth") {
    const mbps = bucket === "1080p" ? 15 : 18;
    return {
      effectivePreset: "smooth",
      bitrateMbps: mbps,
      desc: `${resLabel} · 跨网流畅 ${mbps}M · 60Hz`,
      autoLanUpgraded: false,
    };
  }
  if (preset === "ultra") {
    const mbps = bucket === "1080p" ? 45 : bucket === "2k" ? 60 : 80;
    return {
      effectivePreset: "ultra",
      bitrateMbps: mbps,
      desc: `${resLabel} · 跨网极致 ${mbps}M · 4:4:4`,
      autoLanUpgraded: false,
    };
  }
  const mbps = bucket === "1080p" ? 25 : bucket === "2k" ? 35 : 40;
  return {
    effectivePreset: "office",
    bitrateMbps: mbps,
    desc: `${resLabel} · 跨网超清 ${mbps}M · 4:4:4`,
    autoLanUpgraded: false,
  };
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes < 1024 * 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }
  return `${(bytes / (1024 * 1024 * 1024 * 1024)).toFixed(2)} TB`;
}

interface MergedDevice {
  card: DeviceCard;
  isManual: boolean;
  online: boolean | null;
  connectionKind: string;
}

function SeverityIcon({ severity }: { severity: CheckSeverity }) {
  if (severity === "pass") {
    return <CheckCircle2 className="h-4 w-4 shrink-0 text-emerald-500" />;
  }
  if (severity === "warn") {
    return <ShieldAlert className="h-4 w-4 shrink-0 text-amber-500" />;
  }
  return <XCircle className="h-4 w-4 shrink-0 text-rose-500" />;
}

export default function App() {
  const [view, setView] = useState<PageView>("home");
  const [darkMode, setDarkMode] = useState<boolean>(() => {
    return localStorage.getItem("finedesk_theme") === "dark";
  });

  const [report, setReport] = useState<PreflightReport | null>(null);
  const [diffPreview, setDiffPreview] = useState<SunshineDiffPreview | null>(null);
  const [savedCards, setSavedCards] = useState<DeviceCard[]>([]);
  const [runtimeStatus, setRuntimeStatus] = useState<MoonlightRuntimeStatus | null>(null);
  const [hostPairing, setHostPairing] = useState<HostPairingStatusView | null>(null);
  const [hostOverview, setHostOverview] = useState<HostSetupOverview | null>(null);
  const [audioEnv, setAudioEnv] = useState<AudioEnvironmentStatus | null>(null);
  const [installingVbCable, setInstallingVbCable] = useState(false);
  const [fixingAudioRouting, setFixingAudioRouting] = useState(false);
  const [autoEnableMicOnConnect, setAutoEnableMicOnConnectState] = useState(true);
  const [minimizeToTrayOnClose, setMinimizeToTrayOnCloseState] = useState(true);
  const [autoStartStatus, setAutoStartStatus] = useState<AutoStartStatus | null>(null);
  const [togglingAutoStart, setTogglingAutoStart] = useState(false);
  const [resumingWan, setResumingWan] = useState(false);
  const [cachedTsPeers, setCachedTsPeers] = useState<TailscalePeerSummary[]>(() => {
    try {
      const raw = localStorage.getItem("finedesk_cached_ts_peers");
      if (!raw) return [];
      const parsed = JSON.parse(raw);
      return Array.isArray(parsed) ? (parsed as TailscalePeerSummary[]) : [];
    } catch {
      return [];
    }
  });
  const [hostMuteStatus, setHostMuteStatus] = useState<HostMuteStatusView | null>(null);
  const [selectedMuteSinkId, setSelectedMuteSinkId] = useState("");
  const [updatingHostMute, setUpdatingHostMute] = useState(false);
  const [loading, setLoading] = useState(true);

  const [connectingIp, setConnectingIp] = useState<string | null>(null);
  const [streamingState, setStreamingState] = useState<StreamStateEvent>({
    streaming: false,
    host_name: null,
    host_ip: null,
  });
  const [toastMsg, setToastMsg] = useState<{ text: string; isError?: boolean } | null>(null);
  const [pingMap, setPingMap] = useState<Record<string, TailscalePingResult>>({});
  const [openMenuIp, setOpenMenuIp] = useState<string | null>(null);

  const [overlayVisible, setOverlayVisible] = useState(false);
  const [showAddModal, setShowAddModal] = useState(false);
  const [editingCard, setEditingCard] = useState<DeviceCard | null>(null);
  const [showUnifiedAddModal, setShowUnifiedAddModal] = useState(false);
  const [unifiedAddInitialTab, setUnifiedAddInitialTab] = useState<"code" | "manual">("code");
  const [showShareModal, setShowShareModal] = useState(false);

  // Step 3: Temporary Assistance Invite & Cross-Internet Foolproof Onboarding state
  const [activeTempInvite, setActiveTempInvite] = useState<TempInviteView | null>(null);
  const [showHostInviteModal, setShowHostInviteModal] = useState(false);
  const [showWanModal, setShowWanModal] = useState(false);
  const [engineTrayStatus, setEngineTrayStatus] = useState<EngineTrayStatusView | null>(null);
  const [applyingSilentMode, setApplyingSilentMode] = useState(false);
  const [exportedShareCode, setExportedShareCode] = useState("");

  // ToDesk-style first-time connect password modal
  const [passwordModal, setPasswordModal] = useState<{
    card: DeviceCard;
    bridgeOnline: boolean;
    bridgeSunshineBound: boolean;
    allowPasswordPairing: boolean;
  } | null>(null);
  const [connectPwdInput, setConnectPwdInput] = useState("");
  const [waitingHostApproval, setWaitingHostApproval] = useState(false);
  const [connectModalError, setConnectModalError] = useState<string | null>(null);

  // Host password & One-Click Host Activation modals
  const [showHostAuthModal, setShowHostAuthModal] = useState(false);
  const [showHostEnableModal, setShowHostEnableModal] = useState(false);
  const [optApplyOptimalConfig, setOptApplyOptimalConfig] = useState(true);
  const [optEnableScopedRdp, setOptEnableScopedRdp] = useState(false);
  const [optTakeoverExisting, setOptTakeoverExisting] = useState(true);
  const [optAllowLanPairing, setOptAllowLanPairing] = useState(true);
  const [showManualLegacyBind, setShowManualLegacyBind] = useState(false);
  const [enablingHost, setEnablingHost] = useState(false);
  const [hostSetupProgress, setHostSetupProgress] = useState<HostSetupProgressEvent | null>(null);
  const [hostSetupResult, setHostSetupResult] = useState<OneClickHostResult | null>(null);
  const [hostSetupError, setHostSetupError] = useState<string | null>(null);
  const [showSetupLogs, setShowSetupLogs] = useState(false);
  const [showPwdPlain, setShowPwdPlain] = useState(false);
  const [customHostPwd, setCustomHostPwd] = useState("");
  const [sunshineUser, setSunshineUser] = useState("");
  const [sunshinePass, setSunshinePass] = useState("");
  const [hostAuthError, setHostAuthError] = useState<string | null>(null);
  const [bindingSunshine, setBindingSunshine] = useState(false);
  const [copiedHostPwd, setCopiedHostPwd] = useState(false);
  const [copiedIpKey, setCopiedIpKey] = useState<string | null>(null);

  // P1-2, Step 1 & Step 2: Fast P2P file/folder batch transfer + DPAPI passwords + P2P Chat + Host incoming session
  const [receivedFiles, setReceivedFiles] = useState<IncomingFileReceived[]>([]);
  const [savedPwdHosts, setSavedPwdHosts] = useState<string[]>([]);
  const [incomingSession, setIncomingSession] = useState<HostIncomingSessionStatus | null>(null);
  const [disconnectingIncoming, setDisconnectingIncoming] = useState(false);
  const [fileModalCard, setFileModalCard] = useState<DeviceCard | null>(null);
  const [queuedFiles, setQueuedFiles] = useState<PickedFileInfo[]>([]);
  const [filePathInput, setFilePathInput] = useState("");
  const [filePwdInput, setFilePwdInput] = useState("");
  const [overrideFilePwd, setOverrideFilePwd] = useState(false);
  const [sendingFile, setSendingFile] = useState(false);
  const [fileBatchIndex, setFileBatchIndex] = useState<{ current: number; total: number } | null>(
    null,
  );
  const [fileProgress, setFileProgress] = useState<FileTransferProgress | null>(null);
  const [fileBatchResults, setFileBatchResults] = useState<FileUploadResponse[]>([]);
  const [fileError, setFileError] = useState<string | null>(null);

  // Step 2: WeChat/QQ-style P2P Chat Drawer state
  const [chatHistories, setChatHistories] = useState<Record<string, ChatMessage[]>>({});
  const [unreadChatMap, setUnreadChatMap] = useState<Record<string, number>>({});
  const [activeChatPeer, setActiveChatPeer] = useState<{ ip: string; name: string } | null>(null);
  const [incomingChatBanner, setIncomingChatBanner] = useState<{
    ip: string;
    name: string;
    preview: string;
  } | null>(null);
  const [dragOverWindow, setDragOverWindow] = useState(false);
  const [chatDroppedItems, setChatDroppedItems] = useState<PickedFileInfo[]>([]);
  const [activeFileManagerPeer, setActiveFileManagerPeer] = useState<{
    ip: string;
    name: string;
  } | null>(null);
  const [fmDroppedItems, setFmDroppedItems] = useState<PickedFileInfo[]>([]);
  const activeChatPeerRef = useRef<{ ip: string; name: string } | null>(null);
  const activeFileManagerPeerRef = useRef<{ ip: string; name: string } | null>(null);
  const fileModalCardRef = useRef<DeviceCard | null>(null);

  useEffect(() => {
    activeChatPeerRef.current = activeChatPeer;
  }, [activeChatPeer]);

  useEffect(() => {
    activeFileManagerPeerRef.current = activeFileManagerPeer;
  }, [activeFileManagerPeer]);

  useEffect(() => {
    fileModalCardRef.current = fileModalCard;
  }, [fileModalCard]);

  // Moonlight fallback setup modal (only if auto-download fails or opened from Diagnostics)
  const [showRuntimeModal, setShowRuntimeModal] = useState(false);
  const [localZipInput, setLocalZipInput] = useState("");
  const [installingRuntime, setInstallingRuntime] = useState(false);
  const [downloadProgress, setDownloadProgress] = useState<DownloadProgressEvent | null>(null);
  const [runtimeError, setRuntimeError] = useState<string | null>(null);
  const [updateState, setUpdateState] = useState<UpdateStateSnapshot | null>(null);
  const [showUpdateModal, setShowUpdateModal] = useState(false);
  const [updateStagingPath, setUpdateStagingPath] = useState<string | null>(null);
  const [updateBusy, setUpdateBusy] = useState(false);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [showWolWizard, setShowWolWizard] = useState(false);
  const [wakingIp, setWakingIp] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    void getUpdateState()
      .then((snap) => {
        if (!active) return;
        setUpdateState(snap);
        if (snap.popup_visible && snap.update_available) {
          setShowUpdateModal(true);
        }
      })
      .catch(() => {});

    const unlistenUpdatePromise = listen<UpdateStateSnapshot>("app://update-state", (ev) => {
      if (!active) return;
      setUpdateState(ev.payload);
      if (ev.payload.popup_visible && ev.payload.update_available) {
        setShowUpdateModal(true);
      }
    });

    const unlistenWolPromise = listen<WolWakeResult>("wol://woke-target", (ev) => {
      if (!active) return;
      showToast(`代唤醒助手：${ev.payload.message}`);
    });

    return () => {
      active = false;
      void unlistenUpdatePromise.then((fn) => fn());
      void unlistenWolPromise.then((fn) => fn());
    };
  }, []);

  async function handleManualUpdateCheck() {
    setCheckingUpdate(true);
    try {
      const snap = await checkAppUpdateV2(true);
      setUpdateState(snap);
      if (snap.update_available) {
        setShowUpdateModal(true);
      } else {
        showToast(snap.detail, snap.stage === "error");
      }
    } catch (err) {
      showToast(`检查更新失败：${String(err)}`, true);
    } finally {
      setCheckingUpdate(false);
    }
  }

  async function handleWakeDevice(card: DeviceCard) {
    const mac = card.mac_address?.trim();
    if (!mac) {
      showToast("该设备尚未记录网卡 MAC 地址，请先填写 MAC 或打开「远程开机向导」", true);
      openAddDeviceDialog(card);
      return;
    }
    setWakingIp(card.tailscale_ip);
    try {
      const res = await wakeDeviceWol({
        macAddress: mac,
        targetName: card.name,
        lanIp: card.lan_ip ?? card.tailscale_ip,
        subnetMask: card.subnet_mask ?? null,
        wolBroadcastIp: card.wol_broadcast_ip ?? null,
        wolPort: card.wol_port ?? null,
        wolRelayEnabled: Boolean(card.wol_relay_enabled),
        wolChannelId: card.wol_channel_id ?? null,
      });
      showToast(res.message);
    } catch (err) {
      showToast(`远程开机失败：${String(err)}`, true);
    } finally {
      setWakingIp(null);
    }
  }

  // Manual 4-digit PIN fallback modal
  const [pairInfo, setPairInfo] = useState<{ host: string; pin: string; note?: string } | null>(
    null,
  );

  // Add / Edit Device form state
  const [newName, setNewName] = useState("");
  const [newIp, setNewIp] = useState("");
  const [newMaxHz, setNewMaxHz] = useState("120");
  const [newPreferWindowed, setNewPreferWindowed] = useState(false);
  const [newMacAddress, setNewMacAddress] = useState("");
  const [newSubnetMask, setNewSubnetMask] = useState("");
  const [newWolBroadcastIp, setNewWolBroadcastIp] = useState("");
  const [newWolRelayEnabled, setNewWolRelayEnabled] = useState(false);

  // P0 8-Digit Blind Mailbox + P1 Lock-Free Clipboard Auto-Capture state
  const [relaySettings, setRelaySettings] = useState<RelaySettings>({
    relay_url: "",
    ttl_secs: 300,
  });
  const [relayUrlDraft, setRelayUrlDraft] = useState("");
  const [relayTtlDraft, setRelayTtlDraft] = useState(300);
  const [testingRelay, setTestingRelay] = useState(false);
  const [savingRelay, setSavingRelay] = useState(false);
  const [relayHealth, setRelayHealth] = useState<RelayHealthResult | null>(null);
  const [relayConfigError, setRelayConfigError] = useState<string | null>(null);

  const [shareAuthKey, setShareAuthKey] = useState("");
  const [editingShareKey, setEditingShareKey] = useState(false);
  const [exportedBundle, setExportedBundle] = useState<PortableClientBundle | null>(null);
  const [shareShortCode, setShareShortCode] = useState<ShortCodeDepositResult | null>(null);
  const [publishingShareShort, setPublishingShareShort] = useState(false);
  const [shareShortError, setShareShortError] = useState<string | null>(null);
  const [copiedShortCode, setCopiedShortCode] = useState(false);
  const [showOfflineLongCode, setShowOfflineLongCode] = useState(false);
  const [editingShareRelay, setEditingShareRelay] = useState(false);
  const [shareNowSec, setShareNowSec] = useState<number>(() => Math.floor(Date.now() / 1000));

  const [watchingClipboard, setWatchingClipboard] = useState(false);
  const [capturedKeyBanner, setCapturedKeyBanner] = useState<string | null>(null);
  const [autoJoiningHostWan, setAutoJoiningHostWan] = useState(false);

  const [copiedBundle, setCopiedBundle] = useState(false);
  const [copiedRules, setCopiedRules] = useState(false);

  // Diagnostics ZIP export & zero-residue host restore state
  const [exportingDiag, setExportingDiag] = useState(false);
  const [diagExportResult, setDiagExportResult] = useState<DiagnosticExportResult | null>(null);
  const [restoreClearCreds, setRestoreClearCreds] = useState(true);
  const [restoreRemoveFw, setRestoreRemoveFw] = useState(true);
  const [restoreConfBak, setRestoreConfBak] = useState(false);
  const [restoreStopSvc, setRestoreStopSvc] = useState(false);
  const [restoringHost, setRestoringHost] = useState(false);
  const [restoreResult, setRestoreResult] = useState<RestoreHostResult | null>(null);
  const [restoreError, setRestoreError] = useState<string | null>(null);

  const showToast = (text: string, isError = false) => {
    setToastMsg({ text, isError });
    setTimeout(() => {
      setToastMsg((cur) => (cur?.text === text ? null : cur));
    }, 3800);
  };

  useEffect(() => {
    const root = document.documentElement;
    if (darkMode) {
      root.classList.add("dark");
      localStorage.setItem("finedesk_theme", "dark");
    } else {
      root.classList.remove("dark");
      localStorage.setItem("finedesk_theme", "light");
    }
    void setWindowTheme(darkMode).catch(() => {});
  }, [darkMode]);

  const refreshAll = async () => {
    setLoading(true);
    try {
      const [
        preflightRes,
        stored,
        rt,
        active,
        pairing,
        overview,
        recFiles,
        pwdHosts,
        incomingSt,
        allChats,
        tempInv,
        traySt,
        relayCfg,
        audioSt,
        clientPrefs,
        autoStartSt,
        hostMuteSt,
      ] = await Promise.all([
        runPreflight(),
        loadSavedDevices().catch(() => [] as DeviceCard[]),
        getMoonlightRuntimeStatus().catch(() => null),
        isStreamActive().catch(() => false),
        getHostPairingStatus().catch(() => null),
        getHostSetupOverview().catch(() => null),
        getReceivedFiles().catch(() => [] as IncomingFileReceived[]),
        getSavedPeerPasswordHosts().catch(() => [] as string[]),
        getHostIncomingSessionStatus().catch(() => null),
        getAllChatHistories().catch(() => ({}) as Record<string, ChatMessage[]>),
        getTempInviteStatus().catch(() => null),
        getEngineTrayStatus().catch(() => null),
        getRelaySettings().catch(() => ({ relay_url: "", ttl_secs: 300 })),
        getLocalAudioStatus().catch(() => null),
        getClientPreferences().catch(() => ({
          auto_enable_mic_on_connect: true,
          minimize_to_tray_on_close: true,
        })),
        getWindowsAutostartStatus().catch(() => null),
        getHostMuteStatus().catch(() => null),
      ]);
      setReport(preflightRes);
      setSavedCards(stored);
      setRuntimeStatus(rt);
      setHostPairing(pairing);
      setHostOverview(overview);
      setAudioEnv(audioSt);
      setAutoEnableMicOnConnectState(clientPrefs.auto_enable_mic_on_connect);
      setMinimizeToTrayOnCloseState(clientPrefs.minimize_to_tray_on_close ?? true);
      setAutoStartStatus(autoStartSt);
      setHostMuteStatus(hostMuteSt);
      if (hostMuteSt) {
        const matchedSafe = hostMuteSt.configured_virtual_sink
          ? hostMuteSt.candidates.find(
              (c) =>
                c.safe_for_mute_sink &&
                c.device_id.toLowerCase() === hostMuteSt.configured_virtual_sink?.toLowerCase(),
            )
          : null;
        const fallbackSafe =
          matchedSafe?.device_id ||
          hostMuteSt.recommended_sink_id ||
          hostMuteSt.candidates.find((c) => c.safe_for_mute_sink)?.device_id ||
          "";
        setSelectedMuteSinkId(fallbackSafe);
      }
      setReceivedFiles(recFiles);
      setSavedPwdHosts(pwdHosts);
      setIncomingSession(incomingSt);
      setChatHistories(allChats);
      setActiveTempInvite(tempInv);
      setEngineTrayStatus(traySt);
      setRelaySettings(relayCfg);
      setRelayUrlDraft(relayCfg.relay_url);
      setRelayTtlDraft(relayCfg.ttl_secs || 300);
      if (pairing) {
        setCustomHostPwd(pairing.access_password);
        if (pairing.sunshine_username) setSunshineUser(pairing.sunshine_username);
      }
      if (rt?.detected_local_archive) {
        setLocalZipInput((prev) => prev || rt.detected_local_archive || "");
      }
      if (!active) {
        setStreamingState({ streaming: false, host_name: null, host_ip: null });
      }
      // Auto-probe saved cards and online Tailscale peers so LAN / <=3ms same-LAN peers turn green
      // and automatically display LAN Ultra dynamic bitrate.
      const probeIps = new Set<string>();
      for (const card of stored) {
        if (card.tailscale_ip) probeIps.add(card.tailscale_ip);
      }
      for (const peer of preflightRes.profile.tailscale.peers) {
        if (peer.online && peer.ipv4) probeIps.add(peer.ipv4);
      }
      for (const ip of probeIps) {
        void pingDeviceLatency(ip)
          .then((res) => {
            setPingMap((prev) => ({ ...prev, [ip]: res }));
          })
          .catch(() => {});
      }
      const hasNvenc = preflightRes.profile.gpus.some((g) => g.supports_nvenc);
      const diff = await previewSunshineConfDiff(true, hasNvenc);
      setDiffPreview(diff);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void refreshAll();

    const unlistenStream = listen<StreamStateEvent>("stream://state-changed", (ev) => {
      setStreamingState(ev.payload);
      if (ev.payload.streaming) {
        setPairInfo(null);
        setPasswordModal(null);
      } else {
        setOverlayVisible(false);
      }
    });
    const unlistenRuntimeReady = listen<MoonlightRuntimeStatus>("runtime://ready", (ev) => {
      setRuntimeStatus(ev.payload);
    });
    const unlistenProgress = listen<DownloadProgressEvent>(
      "runtime://moonlight-progress",
      (ev) => {
        setDownloadProgress(ev.payload);
      },
    );
    const unlistenIncomingPair = listen<IncomingPairApproval>(
      "host://incoming-pair-request",
      () => {
        void getHostPairingStatus().then(setHostPairing).catch(() => {});
      },
    );
    const unlistenPairingUpdated = listen<HostPairingStatusView>("host://pairing-updated", (ev) => {
      setHostPairing(ev.payload);
      setCustomHostPwd(ev.payload.access_password);
      void getHostSetupOverview().then(setHostOverview).catch(() => {});
      void runPreflight().then(setReport).catch(() => {});
    });
    const unlistenSetupProgress = listen<HostSetupProgressEvent>("host://setup-progress", (ev) => {
      setHostSetupProgress(ev.payload);
    });
    const unlistenFileReceived = listen<IncomingFileReceived>("host://file-received", (ev) => {
      setReceivedFiles((prev) => [ev.payload, ...prev].slice(0, 5));
      showToast(
        ev.payload.is_folder
          ? `已收到来自 ${ev.payload.sender_name} 的文件夹：${ev.payload.file_name}（共 ${ev.payload.item_count ?? 0} 个文件）`
          : `已收到来自 ${ev.payload.sender_name} 的文件：${ev.payload.file_name}`,
      );
    });
    const appendChatToState = (msg: ChatMessage, isIncoming: boolean) => {
      const key = msg.peer_ip.trim().toLowerCase();
      setChatHistories((prev) => {
        const cur = prev[key] ?? [];
        if (cur.some((m) => m.id === msg.id)) return prev;
        return { ...prev, [key]: [...cur, msg].slice(-200) };
      });
      if (isIncoming) {
        const openedIp = activeChatPeerRef.current?.ip.trim().toLowerCase();
        if (openedIp !== key) {
          setUnreadChatMap((prev) => ({ ...prev, [key]: (prev[key] ?? 0) + 1 }));
          if (msg.kind === "text") {
            const shortPreview = msg.text.length > 36 ? `${msg.text.slice(0, 36)}…` : msg.text;
            showToast(`「${msg.sender_name}」发来消息：${shortPreview}`);
            setIncomingChatBanner({ ip: msg.peer_ip, name: msg.sender_name, preview: shortPreview });
          }
        }
      }
    };
    const unlistenChatReceived = listen<ChatMessage>("host://chat-received", (ev) => {
      appendChatToState(ev.payload, true);
    });
    const unlistenChatUpdated = listen<ChatMessage>("client://chat-updated", (ev) => {
      appendChatToState(ev.payload, false);
    });
    const unlistenFileProgress = listen<FileTransferProgress>(
      "client://file-transfer-progress",
      (ev) => {
        setFileProgress(ev.payload);
      },
    );
    const unlistenPeerPwds = listen<string[]>("client://peer-passwords-updated", (ev) => {
      setSavedPwdHosts(ev.payload);
    });
    const unlistenDevicesUpdated = listen<DeviceCard[]>("client://devices-updated", (ev) => {
      setSavedCards(ev.payload);
    });
    const unlistenMutualTrust = listen<{ peer_name: string; trusted_ips: string[] }>(
      "host://mutual-trust-established",
      (ev) => {
        showToast(
          `「${ev.payload.peer_name}」已通过专属连接码绑定本机，自动建立双向信任（聊天与传文件免密）`,
        );
        void getSavedPeerPasswordHosts()
          .then(setSavedPwdHosts)
          .catch(() => {});
      },
    );
    const unlistenInviteUpdated = listen<TempInviteView | null>("host://invite-updated", (ev) => {
      setActiveTempInvite(ev.payload);
    });
    const unlistenTsRecovered = listen<TailscaleResumeOutcome>(
      "network://tailscale-recovered",
      (ev) => {
        showToast(ev.payload.detail || "跨外网私网已自动恢复连接");
        void refreshAll();
      },
    );
    const unlistenDragDrop = getCurrentWebview().onDragDropEvent((event) => {
      if (event.payload.type === "enter" || event.payload.type === "over") {
        setDragOverWindow(true);
      } else if (event.payload.type === "leave") {
        setDragOverWindow(false);
      } else if (event.payload.type === "drop") {
        setDragOverWindow(false);
        const paths = event.payload.paths;
        if (paths && paths.length > 0) {
          void inspectLocalPaths(paths)
            .then((items) => {
              if (items.length === 0) return;
              if (activeFileManagerPeerRef.current) {
                setFmDroppedItems(items);
              } else if (activeChatPeerRef.current) {
                setChatDroppedItems(items);
              } else if (fileModalCardRef.current) {
                setQueuedFiles((prev) => {
                  const seen = new Set(prev.map((x) => x.path));
                  return [...prev, ...items.filter((x) => !seen.has(x.path))];
                });
                setFileBatchResults([]);
              } else {
                showToast("提示：请先点开目标电脑的「对话」或「传文件」窗口，再把文件/文件夹拖进来");
              }
            })
            .catch(() => {});
        }
      }
    });
    const closeMenus = () => setOpenMenuIp(null);
    window.addEventListener("click", closeMenus);

    // Lightweight local poll (read-only Win32 UDP table + 127.0.0.1:47989/serverinfo, zero log noise)
    // so the Host PC immediately shows a prominent red One-Click Disconnect bar when being controlled.
    const incomingPoll = window.setInterval(() => {
      void getHostIncomingSessionStatus()
        .then(setIncomingSession)
        .catch(() => {});
    }, 2500);

    return () => {
      window.clearInterval(incomingPoll);
      window.removeEventListener("click", closeMenus);
      void unlistenStream.then((fn) => fn());
      void unlistenRuntimeReady.then((fn) => fn());
      void unlistenProgress.then((fn) => fn());
      void unlistenIncomingPair.then((fn) => fn());
      void unlistenPairingUpdated.then((fn) => fn());
      void unlistenSetupProgress.then((fn) => fn());
      void unlistenFileReceived.then((fn) => fn());
      void unlistenChatReceived.then((fn) => fn());
      void unlistenChatUpdated.then((fn) => fn());
      void unlistenFileProgress.then((fn) => fn());
      void unlistenPeerPwds.then((fn) => fn());
      void unlistenDevicesUpdated.then((fn) => fn());
      void unlistenMutualTrust.then((fn) => fn());
      void unlistenInviteUpdated.then((fn) => fn());
      void unlistenTsRecovered.then((fn) => fn());
      void unlistenDragDrop.then((fn) => fn());
    };
  }, []);

  useEffect(() => {
    if (
      report?.profile.tailscale.installed &&
      report.profile.tailscale.backend_state === "Running" &&
      report.profile.tailscale.peers.length > 0
    ) {
      const offlineSnapshot = report.profile.tailscale.peers.map((p) => ({
        ...p,
        online: false,
        connection_kind: "offline",
      }));
      setCachedTsPeers(offlineSnapshot);
      try {
        localStorage.setItem("finedesk_cached_ts_peers", JSON.stringify(offlineSnapshot));
      } catch {
        // ignore storage quota errors
      }
    }
  }, [report]);

  const devices = useMemo<MergedDevice[]>(() => {
    const livePeers = report?.profile.tailscale.peers ?? [];
    const peers =
      livePeers.length > 0
        ? livePeers
        : report?.profile.tailscale.backend_state === "Running"
          ? []
          : cachedTsPeers;
    const peerByIp = new Map<string, TailscalePeerSummary>();
    for (const p of peers) {
      if (p.ipv4) peerByIp.set(p.ipv4, p);
    }

    const result: MergedDevice[] = [];
    const seenIps = new Set<string>();

    for (const card of savedCards) {
      const peer = peerByIp.get(card.tailscale_ip);
      seenIps.add(card.tailscale_ip);
      result.push({
        card,
        isManual: true,
        online: peer ? peer.online : null,
        connectionKind: peer ? peer.connection_kind : "unknown",
      });
    }

    for (const p of peers) {
      const ip = p.ipv4;
      if (!ip || seenIps.has(ip)) continue;
      result.push({
        card: {
          id: `ts-${ip}`,
          name: p.host_name,
          tailscale_ip: ip,
          app_name: "Desktop",
          host_max_refresh_hz: 120,
          preferred_width: 1920,
          preferred_height: 1080,
          target_fps: 120,
          bitrate_kbps: 35000,
          yuv444: true,
          rdp_fallback_enabled: true,
        },
        isManual: false,
        online: p.online,
        connectionKind: p.connection_kind,
      });
    }

    return result;
  }, [savedCards, report, cachedTsPeers]);

  const tailscaleOnline =
    report?.profile.tailscale.installed &&
    report?.profile.tailscale.backend_state === "Running";

  const localLanIps = hostPairing?.lan_ipv4_addresses ?? hostOverview?.lan_ipv4_addresses ?? [];
  const primaryLanIp = localLanIps[0] ?? null;
  const lanModeReady = Boolean(primaryLanIp) && (hostPairing?.allow_lan_pairing ?? true);

  const selfIpSet = useMemo(() => {
    const s = new Set<string>(["127.0.0.1", "localhost", "::1"]);
    const selfTs = report?.profile.tailscale.self_ipv4?.trim().toLowerCase();
    if (selfTs) s.add(selfTs);
    for (const lan of localLanIps) {
      const clean = lan.trim().toLowerCase();
      if (clean) s.add(clean);
    }
    return s;
  }, [report?.profile.tailscale.self_ipv4, localLanIps]);

  const isSelfIp = (ip: string): boolean => {
    const clean = ip.trim().toLowerCase();
    return selfIpSet.has(clean) || clean.startsWith("127.");
  };

  const hostReady =
    Boolean(report?.profile.sunshine.installed) &&
    Boolean(report?.profile.sunshine.all_required_ports_open) &&
    (Boolean(tailscaleOnline) || lanModeReady);

  const hostWarmingUp =
    Boolean(report?.profile.sunshine.installed) &&
    !Boolean(report?.profile.sunshine.all_required_ports_open) &&
    (Boolean(tailscaleOnline) || lanModeReady);

  const hostFirewallMissing = Boolean(
    hostOverview &&
      (!hostOverview.pairing_bridge_fw_ready ||
        (lanModeReady &&
          !tailscaleOnline &&
          hostOverview.pairing_bridge_fw_scope === "tailscale_only")),
  );

  const hostFullyReady = Boolean(hostReady && hostPairing?.sunshine_bound && !hostFirewallMissing);

  // Auto-poll preflight & pairing status while freshly installed Sunshine is warming up GPU
  // encoders (~10-25s) so brand-new users watch the status dot flip smoothly to green with 0 clicks.
  useEffect(() => {
    if (!hostWarmingUp) return;
    let ticks = 0;
    const timer = window.setInterval(() => {
      ticks += 1;
      void Promise.all([
        runPreflight().then(setReport).catch(() => {}),
        getHostPairingStatus().then(setHostPairing).catch(() => {}),
        getHostSetupOverview().then(setHostOverview).catch(() => {}),
      ]);
      if (ticks >= 15) {
        window.clearInterval(timer);
      }
    }, 3000);
    return () => window.clearInterval(timer);
  }, [hostWarmingUp]);

  const blockingAlert = useMemo<
    {
      text: string;
      actionLabel: string;
      actionType: "diagnostics" | "wan_wizard" | "resume_wan" | "open_ts_machines";
      tone: "warn" | "info";
    } | null
  >(() => {
    if (autoStartStatus?.running_from_temp_dir) {
      return {
        text: "检测到 FineDesk 正在压缩包临时目录运行：请先将整个压缩包解压到固定文件夹（如 D:\\FineDesk）再打开，否则重启后开机自启不会生效。",
        actionLabel: "查看路径",
        actionType: "diagnostics",
        tone: "warn",
      };
    }
    if (!report) return null;
    if (report.profile.proxy.fake_ip_hijack_detected) {
      return {
        text: "检测到代理软件拦截了组网域名，可能导致无法直连。请一键复制避让规则。",
        actionLabel: "去处理",
        actionType: "diagnostics",
        tone: "warn",
      };
    }
    if (report.profile.proxy.tun_route_hijack_detected) {
      return {
        text: `检测到代理软件开启了 TUN 全局网卡（${report.profile.proxy.tun_interface_ip || "198.18.x.x"}），会劫持远程直连导致鼠标发粘和卡顿，建议关闭 TUN（改用系统代理）。`,
        actionLabel: "查看处理",
        actionType: "diagnostics",
        tone: "warn",
      };
    }
    if (!report.profile.tailscale.installed) {
      if (primaryLanIp) {
        return {
          text: `当前处于纯局域网直连模式（本机 IP：${primaryLanIp}），同局域网免账号秒连；如需跨外网远程，点右侧即可一键傻瓜化入网。`,
          actionLabel: "跨外网设置",
          actionType: "wan_wizard",
          tone: "info",
        };
      }
      return {
        text: "跨外网连接：粘贴办公室主机的专属连接码即可免浏览器自动入网并完成配对。",
        actionLabel: "粘贴专属码",
        actionType: "wan_wizard",
        tone: "warn",
      };
    }
    if (report.profile.tailscale.backend_state !== "Running") {
      const canAutoResume =
        report.profile.tailscale.backend_state !== "NeedsLogin" &&
        report.profile.tailscale.backend_state !== "NeedsMachineAuth";
      if (canAutoResume) {
        return {
          text: primaryLanIp
            ? `跨外网私网未处于运行态（当前：${report.profile.tailscale.backend_state}，局域网 ${primaryLanIp} 可直连）；点击右侧一键唤醒并锁定开机自动重连。`
            : `跨外网私网未处于运行态（当前：${report.profile.tailscale.backend_state}）；点击右侧一键唤醒并锁定开机自动重连。`,
          actionLabel: resumingWan ? "正在唤醒..." : "立即恢复跨网",
          actionType: "resume_wan",
          tone: "warn",
        };
      }
      if (primaryLanIp) {
        return {
          text: `纯局域网直连可用（本机 IP：${primaryLanIp}）；如需跨外网远程，粘贴主机专属码即可免登录一键免密直连。`,
          actionLabel: "跨外网直连",
          actionType: "wan_wizard",
          tone: "info",
        };
      }
      return {
        text: "尚未接入跨外网通道，粘贴办公室主机专属连接码即可免登录一键入网并配对。",
        actionLabel: "粘贴专属码",
        actionType: "wan_wizard",
        tone: "warn",
      };
    }
    if (report.profile.tailscale.key_expiry) {
      const expMs = Date.parse(report.profile.tailscale.key_expiry);
      if (!Number.isNaN(expMs)) {
        const daysLeft = Math.ceil((expMs - Date.now()) / (24 * 3600 * 1000));
        if (daysLeft <= 14) {
          return {
            text:
              daysLeft <= 0
                ? "检测到本机跨网节点密钥已过期，可能导致远程失联。建议前往控制台为本机关闭「密钥过期（Disable key expiry）」。"
                : `检测到本机跨网节点密钥将在 ${daysLeft} 天后过期，建议前往控制台为本机关闭「密钥过期（Disable key expiry）」，以后永久不断联。`,
            actionLabel: "关闭密钥过期",
            actionType: "open_ts_machines",
            tone: "warn",
          };
        }
      }
    }
    return null;
  }, [report, primaryLanIp, resumingWan, autoStartStatus]);

  const diagnosticIssueCount = useMemo(() => {
    if (!report) return 0;
    return report.items.filter((i) => i.severity === "fail").length;
  }, [report]);

  const upsertCard = async (card: DeviceCard) => {
    const next = savedCards.some((c) => c.tailscale_ip === card.tailscale_ip)
      ? savedCards.map((c) => (c.tailscale_ip === card.tailscale_ip ? card : c))
      : [...savedCards, card];
    setSavedCards(next);
    await saveDevices(next);
  };

  const handleChangePreset = async (item: MergedDevice, preset: QualityPreset) => {
    const spec = QUALITY_PRESETS[preset];
    const nativeHz = Math.max(60, item.card.host_max_refresh_hz || 120);
    await upsertCard({
      ...item.card,
      bitrate_kbps: spec.bitrateKbps,
      yuv444: spec.yuv444,
      target_fps: spec.maxFps ?? nativeHz,
    });
    const ping = pingMap[item.card.tailscale_ip];
    const connKind = ping?.reachable ? ping.connection_kind : item.connectionKind;
    const isLan =
      isPrivateLanIpv4(item.card.tailscale_ip) ||
      connKind === "lan_direct" ||
      (connKind === "direct_p2p" &&
        ping?.reachable === true &&
        ping.latency_ms !== null &&
        ping.latency_ms <= 3);
    if (isLan && preset === "office") {
      showToast("当前为局域网极速直连，已自动匹配极致画质；切换跨外网时将自动回落超清防卡顿");
    }
  };

  const handleToggleWindowed = async (item: MergedDevice, preferWindowed: boolean) => {
    await upsertCard({
      ...item.card,
      prefer_windowed: preferWindowed,
    });
  };

  const openAddDeviceDialog = (existing?: DeviceCard) => {
    if (existing) {
      setEditingCard(existing);
      setNewName(existing.name);
      setNewIp(existing.tailscale_ip);
      setNewMaxHz(String(existing.host_max_refresh_hz));
      setNewPreferWindowed(Boolean(existing.prefer_windowed));
      setNewMacAddress(existing.mac_address ?? "");
      setNewSubnetMask(existing.subnet_mask ?? "");
      setNewWolBroadcastIp(existing.wol_broadcast_ip ?? "");
      setNewWolRelayEnabled(Boolean(existing.wol_relay_enabled));
    } else {
      setEditingCard(null);
      setNewName("");
      setNewIp("");
      setNewMaxHz("120");
      setNewPreferWindowed(false);
      setNewMacAddress("");
      setNewSubnetMask("");
      setNewWolBroadcastIp("");
      setNewWolRelayEnabled(false);
    }
    setShowAddModal(true);
  };

  const handleSaveDeviceForm = async () => {
    const ip = newIp.trim();
    const name = newName.trim() || ip;
    if (!ip) return;

    const hz = Math.min(240, Math.max(60, Number(newMaxHz) || 120));
    const card: DeviceCard = editingCard
      ? {
          ...editingCard,
          name,
          tailscale_ip: ip,
          host_max_refresh_hz: hz,
          target_fps: hz,
          prefer_windowed: newPreferWindowed,
          mac_address: newMacAddress.trim() || null,
          subnet_mask: newSubnetMask.trim() || null,
          wol_broadcast_ip: newWolBroadcastIp.trim() || null,
          wol_relay_enabled: newWolRelayEnabled,
        }
      : {
          id: `dev-${Date.now()}`,
          name,
          tailscale_ip: ip,
          app_name: "Desktop",
          host_max_refresh_hz: hz,
          preferred_width: 1920,
          preferred_height: 1080,
          target_fps: hz,
          bitrate_kbps: 35000,
          yuv444: true,
          rdp_fallback_enabled: true,
          prefer_windowed: newPreferWindowed,
          mac_address: newMacAddress.trim() || null,
          lan_ip: ip,
          subnet_mask: newSubnetMask.trim() || null,
          wol_broadcast_ip: newWolBroadcastIp.trim() || null,
          wol_relay_enabled: newWolRelayEnabled,
        };

    const next = [
      ...savedCards.filter(
        (c) =>
          c.tailscale_ip !== ip &&
          (!editingCard || c.tailscale_ip !== editingCard.tailscale_ip),
      ),
      card,
    ];
    setSavedCards(next);
    await saveDevices(next);
    setShowAddModal(false);
    setEditingCard(null);
    void pingDeviceLatency(ip)
      .then((res) => setPingMap((prev) => ({ ...prev, [ip]: res })))
      .catch(() => {});
  };

  const handleDeleteCard = async (ip: string) => {
    const next = savedCards.filter((c) => c.tailscale_ip !== ip);
    setSavedCards(next);
    await saveDevices(next);
  };

  const openUnifiedAddModal = (tab: "code" | "manual" = "code") => {
    setUnifiedAddInitialTab(tab);
    setShowUnifiedAddModal(true);
  };

  const formatMmSs = (expiresAtUnix: number): string => {
    const diff = Math.max(0, expiresAtUnix - shareNowSec);
    const m = Math.floor(diff / 60);
    const s = diff % 60;
    return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  };

  const handleSaveRelayConfig = async (
    urlOverride?: string,
    ttlOverride?: number,
    runHealthCheck = false,
  ): Promise<RelaySettings | null> => {
    const url = (urlOverride ?? relayUrlDraft).trim();
    const ttl = ttlOverride ?? relayTtlDraft;
    setRelayConfigError(null);
    setShareShortError(null);

    if (runHealthCheck && url) {
      setTestingRelay(true);
      try {
        const health = await testRelayConnection(url);
        setRelayHealth(health);
        if (!health.reachable) {
          setRelayConfigError(health.detail);
          setShareShortError(health.detail);
          return null;
        }
        const saved = await saveRelaySettings(health.relay_url, ttl);
        setRelaySettings(saved);
        setRelayUrlDraft(saved.relay_url);
        setRelayTtlDraft(saved.ttl_secs);
        setEditingShareRelay(false);
        showToast(`盲信箱已连通并保存（${health.latency_ms}ms）`);
        return saved;
      } catch (err) {
        const msg = String(err);
        setRelayConfigError(msg);
        setShareShortError(msg);
        return null;
      } finally {
        setTestingRelay(false);
      }
    }

    setSavingRelay(true);
    try {
      const saved = await saveRelaySettings(url, ttl);
      setRelaySettings(saved);
      setRelayUrlDraft(saved.relay_url);
      setRelayTtlDraft(saved.ttl_secs);
      setEditingShareRelay(false);
      showToast(saved.relay_url ? "盲信箱地址已保存" : "已清空盲信箱地址（仅用离线长码）");
      return saved;
    } catch (err) {
      const msg = String(err);
      setRelayConfigError(msg);
      setShareShortError(msg);
      return null;
    } finally {
      setSavingRelay(false);
    }
  };

  const handleTestRelayOnly = async () => {
    const url = relayUrlDraft.trim();
    if (!url) {
      setRelayConfigError("请先填写盲信箱地址");
      return;
    }
    setRelayConfigError(null);
    setRelayHealth(null);
    setTestingRelay(true);
    try {
      const health = await testRelayConnection(url);
      setRelayHealth(health);
      if (!health.reachable) {
        setRelayConfigError(health.detail);
      }
    } catch (err) {
      setRelayConfigError(String(err));
    } finally {
      setTestingRelay(false);
    }
  };

  const handlePublishShortCode = async (
    bundleToPublish: PortableClientBundle,
    relayUrlOverride?: string,
  ) => {
    const effectiveUrl = (relayUrlOverride ?? relaySettings.relay_url).trim();
    if (!effectiveUrl) return;
    setPublishingShareShort(true);
    setShareShortError(null);
    try {
      if (shareShortCode) {
        void revokeRelayShortCode(shareShortCode.slot_id, shareShortCode.relay_url).catch(() => {});
      }
      const deposited = await publishShareShortCode(bundleToPublish, effectiveUrl);
      setShareShortCode(deposited);
      setShareNowSec(Math.floor(Date.now() / 1000));
    } catch (err) {
      setShareShortError(String(err));
    } finally {
      setPublishingShareShort(false);
    }
  };

  const handleOpenShareModal = async () => {
    setShowShareModal(true);
    setCopiedBundle(false);
    setCopiedShortCode(false);
    setShareShortError(null);
    setCapturedKeyBanner(null);
    setShowOfflineLongCode(false);

    const latestRelay = await getRelaySettings().catch(() => relaySettings);
    setRelaySettings(latestRelay);
    setRelayUrlDraft(latestRelay.relay_url);
    setEditingShareRelay(!latestRelay.relay_url.trim());

    let keyToUse = shareAuthKey;
    if (!keyToUse.trim()) {
      const saved = await getSavedHostWanAuthKey().catch(() => null);
      if (saved) keyToUse = saved;
    }
    setEditingShareKey(!keyToUse.trim());
    const bundle = await handleRegenerateShare(keyToUse, undefined, false);
    if (bundle && latestRelay.relay_url.trim()) {
      void handlePublishShortCode(bundle, latestRelay.relay_url);
    }
  };

  const handleRegenerateShare = async (
    authKeyVal: string,
    reportOverride?: PreflightReport,
    republishShort = true,
  ): Promise<PortableClientBundle | null> => {
    setShareAuthKey(authKeyVal);
    const activeReport = reportOverride ?? report;
    if (!activeReport) return null;
    const hostCard: DeviceCard = {
      id: `host-${activeReport.profile.hostname}`,
      name: activeReport.profile.tailscale.self_hostname || activeReport.profile.hostname,
      tailscale_ip: activeReport.profile.tailscale.self_ipv4 || primaryLanIp || "192.168.1.100",
      app_name: "Desktop",
      host_max_refresh_hz: activeReport.profile.primary_max_refresh_hz || 120,
      preferred_width: 1920,
      preferred_height: 1080,
      target_fps: activeReport.recommended_client_fps || 120,
      bitrate_kbps: 35000,
      yuv444: true,
      rdp_fallback_enabled: activeReport.profile.rdp.enabled_in_registry,
    };
    const bundle = await exportPortableBundle(
      hostCard,
      authKeyVal.trim() ? authKeyVal.trim() : null,
      true,
    );
    setExportedBundle(bundle);
    const code = await encodePortableShareCode(bundle).catch(() => "");
    setExportedShareCode(code);
    if (republishShort && relaySettings.relay_url.trim()) {
      void handlePublishShortCode(bundle, relaySettings.relay_url);
    }
    return bundle;
  };

  // Countdown tick while Host Share Modal displays an active 8-digit short code
  useEffect(() => {
    if (!showShareModal || !shareShortCode) return;
    const timer = window.setInterval(() => {
      setShareNowSec(Math.floor(Date.now() / 1000));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [showShareModal, shareShortCode]);

  // P1: Strictly scoped lock-free clipboard auto-capture ONLY while Share Modal needs an AuthKey
  useEffect(() => {
    if (!showShareModal || (!editingShareKey && shareAuthKey.trim().length > 0)) {
      if (watchingClipboard) {
        setWatchingClipboard(false);
        void stopAuthKeyClipboardWatch().catch(() => {});
      }
      return;
    }

    let active = true;
    setWatchingClipboard(true);
    void startAuthKeyClipboardWatch().catch(() => {});

    const unlisten = listen<CapturedAuthKeyEvent>("host://auth-key-captured", (ev) => {
      if (!active) return;
      const { auth_key, key_preview, host_tailscale_online } = ev.payload;
      setWatchingClipboard(false);
      setShareAuthKey(auth_key);
      setEditingShareKey(false);

      if (!host_tailscale_online) {
        // Host itself has not joined Tailscale yet -> silently auto-join using the captured Reusable key!
        setAutoJoiningHostWan(true);
        setCapturedKeyBanner(
          `✓ 已无锁自动捕获密钥（${key_preview}），正在自动为本机完成静默入网并生成专属码...`,
        );
        void joinTailscaleWithAuthKey(auth_key)
          .then(async (tsSt) => {
            const freshReport = await runPreflight().catch(() => null);
            if (freshReport) setReport(freshReport);
            const bundle = await handleRegenerateShare(auth_key, freshReport ?? undefined, true);
            setCapturedKeyBanner(
              `✓ 已自动捕获密钥（${key_preview}）并完成本机静默入网（${tsSt.self_ipv4 ?? "已在线"}）！`,
            );
            showToast("跨外网密钥已自动捕获，本机已静默入网并刷新专属码！");
            if (bundle && relaySettings.relay_url.trim() && !shareShortCode) {
              void handlePublishShortCode(bundle, relaySettings.relay_url);
            }
          })
          .catch(async (err) => {
            await handleRegenerateShare(auth_key, undefined, true);
            setCapturedKeyBanner(
              `✓ 已捕获密钥并 DPAPI 保存（本机自动入网提示：${String(err)}）`,
            );
          })
          .finally(() => {
            setAutoJoiningHostWan(false);
          });
      } else {
        setCapturedKeyBanner(`✓ 已无锁自动捕获密钥（${key_preview}），已加密保存并更新专属码！`);
        void handleRegenerateShare(auth_key, undefined, true);
        showToast("已无锁自动捕获跨外网密钥并更新专属码！");
      }
    });

    return () => {
      active = false;
      setWatchingClipboard(false);
      void stopAuthKeyClipboardWatch().catch(() => {});
      void unlisten.then((fn) => fn());
    };
  }, [showShareModal, editingShareKey]);

  // Unified one-click smart connect (zero install popup, auto-detects pairing!)
  const handleSmartConnect = async (card: DeviceCard) => {
    setConnectingIp(card.tailscale_ip);
    setConnectModalError(null);
    try {
      const res = await smartConnectDevice(card, null, false);
      if (res.outcome === "connected") {
        const updatedRt = await getMoonlightRuntimeStatus().catch(() => null);
        if (updatedRt) setRuntimeStatus(updatedRt);
        showToast(
          `已连接 ${card.name} · ${res.config.width}×${res.config.height} @ ${res.config.fps}Hz`,
        );
      } else if (res.outcome === "needs_pairing") {
        setConnectPwdInput("");
        setWaitingHostApproval(false);
        setPasswordModal({
          card,
          bridgeOnline: res.bridge_online,
          bridgeSunshineBound: res.bridge_sunshine_bound,
          allowPasswordPairing: res.allow_password_pairing,
        });
      } else if (res.outcome === "manual_pin_fallback") {
        setPairInfo({ host: card.name, pin: res.pin, note: res.reason });
      }
    } catch (err) {
      const msg = String(err);
      if (msg.includes("官方下载源") || msg.includes("Moonlight")) {
        setRuntimeError(msg);
        setShowRuntimeModal(true);
      } else {
        showToast(msg, true);
      }
    } finally {
      setConnectingIp(null);
    }
  };

  const handleSubmitConnectPassword = async (askHostApproval: boolean) => {
    if (!passwordModal) return;
    if (!askHostApproval && !connectPwdInput.trim()) {
      setConnectModalError("请输入对方电脑的 8 位专属连接码或 6 位本机密码");
      return;
    }

    setConnectModalError(null);
    setWaitingHostApproval(true);
    try {
      const res = await smartConnectDevice(
        passwordModal.card,
        askHostApproval ? null : connectPwdInput.trim(),
        askHostApproval,
      );
      if (res.outcome === "connected") {
        setPasswordModal(null);
        void getSavedPeerPasswordHosts()
          .then(setSavedPwdHosts)
          .catch(() => {});
        showToast(`首次验证成功，正在进入 ${passwordModal.card.name} 桌面！`);
      } else if (res.outcome === "manual_pin_fallback") {
        setPasswordModal(null);
        setPairInfo({
          host: passwordModal.card.name,
          pin: res.pin,
          note: "对方 FineDesk 尚未开启免密自动配对，请在对方被控端管理页面输入下方 4 位数字，输完后本机将自动进入桌面：",
        });
      }
    } catch (err) {
      setConnectModalError(String(err));
    } finally {
      setWaitingHostApproval(false);
    }
  };

  const handleDecideIncomingPair = async (requestId: string, approve: boolean) => {
    try {
      const updated = await decideIncomingPairRequest(requestId, approve);
      setHostPairing(updated);
      showToast(approve ? "已允许对方连接本机！" : "已拒绝连接请求");
    } catch (err) {
      showToast(String(err), true);
    }
  };

  const openHostEnableModal = async () => {
    setHostSetupError(null);
    setHostSetupResult(null);
    setHostSetupProgress(null);
    setShowSetupLogs(false);
    setShowManualLegacyBind(false);
    setShowHostEnableModal(true);
    const fresh = await getHostSetupOverview().catch(() => null);
    if (fresh) {
      setHostOverview(fresh);
      setOptApplyOptimalConfig(fresh.config_diff_count > 0 || !fresh.sunshine_installed);
      setOptEnableScopedRdp(fresh.rdp_scoped_fw_ready);
      setOptAllowLanPairing(fresh.allow_lan_pairing);
      setOptTakeoverExisting(
        fresh.sunshine_installed &&
          !fresh.sunshine_bound &&
          fresh.sunshine_auth_state === "configured",
      );
    }
  };

  const handleOneClickEnableHost = async () => {
    setHostSetupError(null);
    setHostSetupResult(null);
    setEnablingHost(true);
    setHostSetupProgress({ stage: "checking", message: "正在准备一键部署环境...", percent: 5 });
    try {
      const res = await oneClickEnableHost({
        installTailscale: false,
        applyOptimalConfig: optApplyOptimalConfig,
        enableScopedRdp: optEnableScopedRdp,
        takeoverExistingCreds: optTakeoverExisting,
        allowLanPairing: optAllowLanPairing,
      });
      setHostSetupResult(res);
      setHostPairing(res.pairing_status);
      setCustomHostPwd(res.pairing_status.access_password);
      void refreshAll();
      showToast("本机被控服务已启用（全静默无托盘、免登录）！");
    } catch (err) {
      setHostSetupError(String(err));
    } finally {
      setEnablingHost(false);
    }
  };

  const handleBindSunshine = async () => {
    setHostAuthError(null);
    setHostSetupError(null);
    setBindingSunshine(true);
    try {
      const updated = await bindSunshineCredentials(sunshineUser, sunshinePass);
      setHostPairing(updated);
      setSunshinePass("");
      setShowManualLegacyBind(false);
      void getHostSetupOverview().then(setHostOverview).catch(() => {});
      showToast("已关联本机被控服务并通过 DPAPI 本地加密保存！");
    } catch (err) {
      setHostAuthError(String(err));
      setHostSetupError(String(err));
    } finally {
      setBindingSunshine(false);
    }
  };

  const handleSaveHostPwd = async (regenerate = false) => {
    setHostAuthError(null);
    try {
      const updated = await updateHostAccessPassword(
        regenerate ? null : customHostPwd,
        hostPairing?.allow_password_pairing ?? true,
      );
      setHostPairing(updated);
      setCustomHostPwd(updated.access_password);
      showToast(regenerate ? "已生成新的 6 位连接密码" : "已保存连接密码");
    } catch (err) {
      setHostAuthError(String(err));
    }
  };

  const handleAllowFirewall = async (includeLan?: boolean) => {
    const allowLan = includeLan ?? hostPairing?.allow_lan_pairing ?? true;
    try {
      await allowPairingBridgeFirewall(allowLan);
      const updated = await getHostPairingStatus().catch(() => null);
      if (updated) setHostPairing(updated);
      showToast(
        allowLan
          ? "已放行仅限加密私网与私有局域网的 47995 端口（严禁公网）"
          : "已放行仅限加密私网的 47995 端口",
      );
    } catch (err) {
      showToast(String(err), true);
    }
  };

  const handleToggleLanPairing = async (allowLan: boolean) => {
    try {
      const updated = await setAllowLanPairing(allowLan);
      setHostPairing(updated);
      showToast(
        allowLan
          ? "已开启同局域网免组网直连与传文件（仅限私有内网段）"
          : "已切回严格仅限加密私网访问模式",
      );
    } catch (err) {
      showToast(String(err), true);
    }
  };

  const handleCopyIpText = async (key: string, ip: string) => {
    await navigator.clipboard.writeText(ip);
    setCopiedIpKey(key);
    setTimeout(() => setCopiedIpKey((cur) => (cur === key ? null : cur)), 1600);
  };

  const handleOpenReceivedDir = async () => {
    try {
      await openReceivedFilesDir();
    } catch (err) {
      showToast(String(err), true);
    }
  };

  const hasSavedPeerPwd = (ip: string) =>
    savedPwdHosts.includes(ip.trim().toLowerCase());

  const openChatDrawer = (ip: string, name: string) => {
    const key = ip.trim().toLowerCase();
    setActiveChatPeer({ ip: ip.trim(), name });
    setUnreadChatMap((prev) => {
      if (!prev[key]) return prev;
      const copy = { ...prev };
      delete copy[key];
      return copy;
    });
    setIncomingChatBanner((cur) =>
      cur && cur.ip.trim().toLowerCase() === key ? null : cur,
    );
  };

  const openFileTransferModal = (card: DeviceCard) => {
    setActiveChatPeer(null);
    setFileModalCard(null);
    setActiveFileManagerPeer({
      ip: card.tailscale_ip.trim(),
      name: card.name,
    });
  };

  const handleClearSavedPeerPwd = async (ip: string) => {
    try {
      const updated = await clearSavedPeerPassword(ip);
      setSavedPwdHosts(updated);
      showToast(`已清除 ${ip} 的本地加密密码记忆`);
    } catch (err) {
      showToast(String(err), true);
    }
  };

  const handleDisconnectIncoming = async () => {
    setDisconnectingIncoming(true);
    try {
      const next = await disconnectIncomingHostSession();
      setIncomingSession(next);
      showToast("已安全断开对方对本机的远程控制！");
    } catch (err) {
      showToast(String(err), true);
    } finally {
      setDisconnectingIncoming(false);
    }
  };

  const appendPickedItemsToQueue = (items: PickedFileInfo[]) => {
    if (items.length === 0) return;
    setQueuedFiles((prev) => {
      const seen = new Set(prev.map((x) => x.path));
      return [...prev, ...items.filter((x) => !seen.has(x.path))];
    });
    setFileBatchResults([]);
    setFileError(null);
  };

  const handlePickLocalFiles = async () => {
    setFileError(null);
    try {
      const picked = await pickLocalFilesToSend();
      appendPickedItemsToQueue(picked);
    } catch (err) {
      setFileError(String(err));
    }
  };

  const handlePickLocalFolder = async () => {
    setFileError(null);
    try {
      const folder = await pickLocalFolderToSend();
      if (folder) appendPickedItemsToQueue([folder]);
    } catch (err) {
      setFileError(String(err));
    }
  };

  const handleAddManualPath = async () => {
    const raw = filePathInput.trim();
    if (!raw) return;
    setFileError(null);
    try {
      const inspected = await inspectLocalPaths([raw]);
      if (inspected.length === 0) {
        setFileError("路径不存在或无法访问，请检查文件或文件夹路径");
        return;
      }
      appendPickedItemsToQueue(inspected);
      setFilePathInput("");
    } catch (err) {
      setFileError(String(err));
    }
  };

  const handleSendFile = async () => {
    if (!fileModalCard) return;
    let itemsToSend = [...queuedFiles];
    const manualPath = filePathInput.trim();
    if (manualPath) {
      const inspected = await inspectLocalPaths([manualPath]).catch(() => []);
      if (inspected.length === 0 && itemsToSend.length === 0) {
        setFileError("路径不存在或无法访问，请先选择文件/文件夹");
        return;
      }
      for (const it of inspected) {
        if (!itemsToSend.some((x) => x.path === it.path)) {
          itemsToSend.push(it);
        }
      }
    }

    if (itemsToSend.length === 0) {
      setFileError("请先点击「选择文件（多选）」「选择文件夹」，或直接拖入本窗口");
      return;
    }

    const useSaved = hasSavedPeerPwd(fileModalCard.tailscale_ip) && !overrideFilePwd;
    let currentPwd: string | null = useSaved ? null : filePwdInput.trim();
    if (!useSaved && !currentPwd) {
      setFileError("请输入对方 FineDesk 底部的 6 位连接密码（验证一次后将自动加密记住）");
      return;
    }

    setFileError(null);
    setFileBatchResults([]);
    setSendingFile(true);
    const results: FileUploadResponse[] = [];

    try {
      for (let i = 0; i < itemsToSend.length; i++) {
        const item = itemsToSend[i];
        setFileBatchIndex({ current: i + 1, total: itemsToSend.length });
        setFileProgress({
          file_name: item.file_name,
          sent_bytes: 0,
          total_bytes: item.size_bytes,
          speed_mbps: 0,
          stage: item.is_folder ? "packing" : "hashing",
        });

        const res = await sendFileToDevice(fileModalCard.tailscale_ip, currentPwd, item.path);
        results.push(res);
        if (currentPwd) {
          currentPwd = null; // saved to DPAPI on first success
          setOverrideFilePwd(false);
          setFilePwdInput("");
          void getSavedPeerPasswordHosts()
            .then(setSavedPwdHosts)
            .catch(() => {});
        }
      }

      setFileBatchResults(results);
      setQueuedFiles([]);
      setFilePathInput("");
      showToast(
        results.length === 1
          ? `${results[0].is_folder ? "文件夹" : "文件"}已极速送达 ${fileModalCard.name}（SHA256 校验通过）`
          : `全部 ${results.length} 项文件/文件夹已极速送达 ${fileModalCard.name}`,
      );
    } catch (err) {
      if (results.length > 0) {
        setFileBatchResults(results);
      }
      const msg = String(err);
      if (msg.includes("SAVED_PASSWORD_REJECTED") || msg.includes("NEEDS_PASSWORD")) {
        setOverrideFilePwd(true);
        setFilePwdInput("");
        setFileError(msg.replace(/^(SAVED_PASSWORD_REJECTED|NEEDS_PASSWORD):\s*/, ""));
      } else {
        setFileError(msg);
      }
    } finally {
      setSendingFile(false);
      setFileBatchIndex(null);
    }
  };

  const handleCopyHostPwd = async () => {
    if (!hostPairing?.access_password) return;
    await navigator.clipboard.writeText(hostPairing.access_password);
    setCopiedHostPwd(true);
    setTimeout(() => setCopiedHostPwd(false), 1800);
  };

  const handleInstallOnline = async () => {
    setInstallingRuntime(true);
    setRuntimeError(null);
    setDownloadProgress({ downloaded_bytes: 0, total_bytes: null, stage: "downloading" });
    try {
      const updated = await installMoonlightOnline();
      setRuntimeStatus(updated);
      setShowRuntimeModal(false);
      showToast("连接引擎已校验并就绪！");
    } catch (err) {
      setRuntimeError(String(err));
    } finally {
      setInstallingRuntime(false);
    }
  };

  const handleApplySilentEngineMode = async () => {
    setApplyingSilentMode(true);
    try {
      await applySilentEngineMode();
      await refreshAll();
      showToast("已开启全静默无托盘模式，后台服务继续正常运行");
    } catch (e) {
      showToast(`开启无托盘模式失败：${String(e)}`, true);
    } finally {
      setApplyingSilentMode(false);
    }
  };

  const handleInstallFromLocal = async (zipOverride?: string) => {
    const path = (zipOverride ?? localZipInput).trim();
    if (!path) {
      setRuntimeError("请输入本地超清画面引擎离线压缩包的完整路径。");
      return;
    }
    setInstallingRuntime(true);
    setRuntimeError(null);
    setDownloadProgress({ downloaded_bytes: 1, total_bytes: 1, stage: "verifying" });
    try {
      const updated = await installMoonlightFromLocalZip(path, true);
      setRuntimeStatus(updated);
      setShowRuntimeModal(false);
      showToast("本地官方包 SHA256 校验通过并已部署就绪！");
    } catch (err) {
      setRuntimeError(String(err));
    } finally {
      setInstallingRuntime(false);
    }
  };

  const handleManualPair = async (card: DeviceCard) => {
    try {
      const info: PairLaunchInfo = await pairHostDevice(card.tailscale_ip);
      setPairInfo({ host: card.name, pin: info.pin });
    } catch (err) {
      showToast(String(err), true);
    }
  };

  const handlePingDevice = async (ip: string) => {
    showToast(`正在探测 ${ip} 延迟...`);
    try {
      const res = await pingDeviceLatency(ip);
      setPingMap((prev) => ({ ...prev, [ip]: res }));
      if (res.reachable) {
        const kindText =
          res.connection_kind === "lan_direct"
            ? "局域网直连"
            : res.connection_kind === "direct_p2p"
              ? "P2P直连"
              : "中继";
        showToast(`${ip} 可达：${kindText} ${res.latency_ms ?? "?"}ms`);
      } else {
        showToast(`${ip} 当前不可达或对方已关机`, true);
      }
    } catch (err) {
      showToast(String(err), true);
    }
  };

  const handleEmergencyRdp = async (ip: string) => {
    try {
      await launchRdpFallback(ip);
      showToast(`已启动系统应急远程桌面 -> ${ip}`);
    } catch (err) {
      showToast(String(err), true);
    }
  };

  const handleStopStream = async () => {
    await stopActiveStream();
    showToast("已安全断开连接");
  };

  const handleToggleOverlay = async () => {
    if (overlayVisible) {
      await closeOverlayPreview();
      setOverlayVisible(false);
    } else {
      await openOverlayPreview(devices[0]?.card);
      setOverlayVisible(true);
    }
  };

  const handleCopyBundle = async (asJson = false) => {
    if (!exportedBundle) return;
    const text =
      asJson || !exportedShareCode
        ? JSON.stringify(exportedBundle, null, 2)
        : `FineDesk 专属连接码（打开 FineDesk 点「粘贴专属码」即可一键自动配对免密直连）：\n${exportedShareCode}`;
    await navigator.clipboard.writeText(text);
    setCopiedBundle(true);
    setTimeout(() => setCopiedBundle(false), 1800);
    showToast(asJson ? "已复制 JSON 配置" : "已复制专属连接码，粘到笔记本即可一键自动配对");
  };

  const handleCopyRules = async () => {
    const snippet = report?.profile.proxy.recommended_rules_snippet;
    if (!snippet) return;
    await navigator.clipboard.writeText(snippet);
    setCopiedRules(true);
    setTimeout(() => setCopiedRules(false), 1800);
  };

  const handleExportDiagZip = async () => {
    setExportingDiag(true);
    try {
      const res = await exportDiagnosticsZip();
      setDiagExportResult(res);
      showToast(`诊断包已导出（已自动脱敏 ${res.redacted_entries_count} 项敏感字段）`);
    } catch (err) {
      showToast(String(err), true);
    } finally {
      setExportingDiag(false);
    }
  };

  const handleRevealDiagZip = async (path: string) => {
    try {
      await revealFileInExplorer(path);
    } catch (err) {
      showToast(String(err), true);
    }
  };

  const handleRestoreHost = async () => {
    if (!restoreClearCreds && !restoreRemoveFw && !restoreConfBak && !restoreStopSvc) {
      setRestoreError("请至少勾选一项需要还原或清理的内容");
      return;
    }
    setRestoreError(null);
    setRestoreResult(null);
    setRestoringHost(true);
    try {
      const res = await oneClickRestoreHost({
        restoreSunshineConf: restoreConfBak,
        removeFirewallRules: restoreRemoveFw,
        clearLocalCredentials: restoreClearCreds,
        stopSunshineService: restoreStopSvc,
      });
      setRestoreResult(res);
      setHostPairing(res.pairing_status);
      void refreshAll();
      showToast("无残留还原清理已完成！");
    } catch (err) {
      setRestoreError(String(err));
    } finally {
      setRestoringHost(false);
    }
  };

  const progressPercent = useMemo(() => {
    if (!downloadProgress) return 0;
    if (downloadProgress.stage === "done") return 100;
    if (downloadProgress.stage === "verifying") return 92;
    if (downloadProgress.stage === "extracting") return 96;
    if (downloadProgress.total_bytes && downloadProgress.total_bytes > 0) {
      return Math.min(
        90,
        Math.round((downloadProgress.downloaded_bytes / downloadProgress.total_bytes) * 90),
      );
    }
    return 15;
  }, [downloadProgress]);

  const incomingRequests = hostPairing?.pending_requests ?? [];

  return (
    <div className="flex h-screen w-screen flex-col overflow-hidden bg-[#f5f7fa] text-slate-900 transition-colors dark:bg-slate-950 dark:text-slate-100">
      {/* Top Minimal Header */}
      <header className="flex h-14 shrink-0 items-center justify-between border-b border-slate-200/80 bg-white/90 px-6 backdrop-blur-md dark:border-slate-800/80 dark:bg-slate-900/80">
        <div className="flex items-center gap-3">
          {view === "diagnostics" ? (
            <button
              onClick={() => setView("home")}
              className="inline-flex items-center gap-1.5 rounded-lg px-2 py-1.5 text-sm font-medium text-slate-600 transition hover:bg-slate-100 hover:text-slate-900 dark:text-slate-300 dark:hover:bg-slate-800 dark:hover:text-white"
            >
              <ArrowLeft className="h-4 w-4" />
              返回我的设备
            </button>
          ) : (
            <div className="flex items-center gap-2.5">
              <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-gradient-to-br from-sky-400 to-indigo-600 text-sm font-bold text-white shadow-sm">
                F
              </div>
              <div className="flex items-baseline gap-2">
                <span className="text-base font-semibold tracking-tight text-slate-900 dark:text-white">
                  FineDesk
                </span>
                <span className="text-xs text-slate-400 dark:text-slate-500">超清远程桌面</span>
              </div>
            </div>
          )}
        </div>

        <div className="flex items-center gap-2">
          {(streamingState.streaming || incomingSession?.active_streaming) && (
            <button
              disabled={
                !streamingState.streaming &&
                (disconnectingIncoming || !incomingSession?.can_disconnect)
              }
              onClick={() => {
                if (streamingState.streaming) {
                  void handleStopStream();
                } else {
                  void handleDisconnectIncoming();
                }
              }}
              title={
                streamingState.streaming
                  ? `断开对 ${streamingState.host_name ?? ""} 的远程控制`
                  : "断开当前远程连接"
              }
              className="inline-flex items-center gap-1.5 rounded-full bg-rose-600 px-3 py-1 text-xs font-semibold text-white shadow-xs transition hover:bg-rose-500 disabled:opacity-60"
            >
              <Power className="h-3.5 w-3.5" />
              {!streamingState.streaming && disconnectingIncoming ? "断开中..." : "断开连接"}
            </button>
          )}

          {updateState && (
            <UpdateBadge state={updateState} onClick={() => setShowUpdateModal(true)} />
          )}

          <button
            type="button"
            onClick={() => setShowWolWizard(true)}
            title="远程遥控开机（WoL）检测向导与跨网代唤醒通道配置"
            className="inline-flex items-center gap-1 rounded-full border border-slate-200 bg-white px-2.5 py-1 text-xs font-medium text-slate-600 transition hover:border-blue-300 hover:bg-blue-50/60 hover:text-blue-700 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300 dark:hover:border-blue-500/40 dark:hover:text-sky-300"
          >
            <Power className="h-3.5 w-3.5 text-blue-500" />
            远程开机
          </button>

          <button
            onClick={() => setShowWanModal(true)}
            title="打开跨外网傻瓜化组网中心（局域网 / 跨外网一键入网）"
            className={`inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-xs font-medium transition ${
              tailscaleOnline
                ? "bg-emerald-50 text-emerald-700 hover:bg-emerald-100 dark:bg-emerald-500/15 dark:text-emerald-300"
                : lanModeReady
                  ? "bg-sky-50 text-sky-700 hover:bg-sky-100 dark:bg-sky-500/15 dark:text-sky-300"
                  : "bg-amber-50 text-amber-700 hover:bg-amber-100 dark:bg-amber-500/15 dark:text-amber-300"
            }`}
          >
            <span
              className={`h-2 w-2 rounded-full ${
                tailscaleOnline
                  ? "bg-emerald-500"
                  : lanModeReady
                    ? "bg-sky-500"
                    : "bg-amber-500"
              }`}
            />
            {tailscaleOnline ? "组网就绪" : lanModeReady ? "局域网直连" : "待连接网络"}
          </button>

          <button
            onClick={refreshAll}
            disabled={loading}
            title="刷新状态"
            className="rounded-lg p-2 text-slate-500 transition hover:bg-slate-100 hover:text-slate-800 dark:text-slate-400 dark:hover:bg-slate-800 dark:hover:text-slate-100"
          >
            <RefreshCw className={`h-4 w-4 ${loading ? "animate-spin" : ""}`} />
          </button>

          <button
            onClick={() => setDarkMode((d) => !d)}
            title={darkMode ? "切换清爽浅色模式" : "切换深色模式"}
            className="rounded-lg p-2 text-slate-500 transition hover:bg-slate-100 hover:text-slate-800 dark:text-slate-400 dark:hover:bg-slate-800 dark:hover:text-slate-100"
          >
            {darkMode ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
          </button>

          <button
            onClick={() => setView(view === "home" ? "diagnostics" : "home")}
            className={`relative inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition ${
              view === "diagnostics"
                ? "bg-blue-50 text-blue-700 dark:bg-blue-500/20 dark:text-blue-300"
                : "text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
            }`}
          >
            <Settings2 className="h-3.5 w-3.5" />
            高级设置
            {diagnosticIssueCount > 0 && (
              <span className="ml-0.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-rose-500 px-1 text-[10px] font-semibold text-white">
                {diagnosticIssueCount}
              </span>
            )}
          </button>
        </div>
      </header>

      {/* Main Scrollable Content */}
      <main className="relative flex-1 overflow-y-auto">
        {view === "home" ? (
          <div className="mx-auto max-w-[920px] px-6 py-7">
            {/* Active Temporary Assistance Invite Strip (Calm Blue, Non-Alarming) */}
            {activeTempInvite && (
              <div className="mb-4 flex items-center justify-between gap-3 rounded-2xl border border-indigo-200 bg-indigo-50/85 px-4 py-3 text-xs shadow-2xs dark:border-indigo-500/35 dark:bg-indigo-500/15">
                <div className="flex min-w-0 items-center gap-3">
                  <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl bg-indigo-600 text-white">
                    <UserPlus className="h-4 w-4" />
                  </div>
                  <div className="min-w-0">
                    <div className="truncate font-semibold text-slate-900 dark:text-white">
                      {activeTempInvite.status === "waiting"
                        ? `临时协助邀请生效中 · 临时密码 ${activeTempInvite.temp_password}`
                        : `「${activeTempInvite.guest_name ?? activeTempInvite.guest_ip ?? "协助方"}」正在临时协助本机`}
                    </div>
                    <div className="mt-0.5 truncate text-slate-600 dark:text-slate-300">
                      {activeTempInvite.auto_revoke_on_disconnect
                        ? "对方断开连接后自动销毁并解绑访客证书，不泄露本机固定密码"
                        : "临时邀请有效期内可随时点击右侧按钮立即撤销"}
                    </div>
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <button
                    onClick={async () => {
                      await navigator.clipboard.writeText(activeTempInvite.share_text);
                      showToast("已复制临时协助邀请文案");
                    }}
                    className="rounded-xl border border-indigo-200 bg-white px-2.5 py-1.5 text-xs font-medium text-indigo-700 hover:bg-indigo-50 dark:border-indigo-500/35 dark:bg-slate-900 dark:text-indigo-300"
                  >
                    复制邀请码
                  </button>
                  <button
                    onClick={() => setShowHostInviteModal(true)}
                    className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-200"
                  >
                    详情
                  </button>
                  <button
                    onClick={() =>
                      void revokeTempInvite()
                        .then(() => {
                          setActiveTempInvite(null);
                          showToast("已撤销临时协助邀请");
                        })
                        .catch((e) => showToast(String(e), true))
                    }
                    className="rounded-xl bg-rose-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-rose-500"
                  >
                    撤销邀请
                  </button>
                </div>
              </div>
            )}

            {/* Incoming P2P Chat Quick-Reply Banner */}
            {incomingChatBanner && (
              <div className="mb-4 flex items-center justify-between gap-3 rounded-2xl border border-blue-200 bg-blue-50/90 px-4 py-3 text-xs shadow-2xs dark:border-blue-500/35 dark:bg-blue-500/15">
                <div className="flex min-w-0 items-center gap-3">
                  <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl bg-blue-600 text-white">
                    <MessageSquare className="h-4 w-4" />
                  </div>
                  <div className="min-w-0">
                    <div className="truncate font-semibold text-slate-900 dark:text-white">
                      来自「{incomingChatBanner.name}」（{incomingChatBanner.ip}）的新消息
                    </div>
                    <div className="mt-0.5 truncate text-slate-600 dark:text-slate-300">
                      {incomingChatBanner.preview}
                    </div>
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <button
                    onClick={() => openChatDrawer(incomingChatBanner.ip, incomingChatBanner.name)}
                    className="rounded-xl bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-blue-500"
                  >
                    打开对话
                  </button>
                  <button
                    onClick={() => setIncomingChatBanner(null)}
                    className="rounded-lg p-1 text-slate-400 hover:bg-blue-100 dark:hover:bg-blue-500/20"
                  >
                    <X className="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>
            )}

            {/* Host Paused Session Strip (Client closed Moonlight without closing host app) */}
            {!incomingSession?.active_streaming &&
              incomingSession?.app_running_or_paused &&
              incomingSession.can_disconnect && (
                <div className="mb-4 flex items-center justify-between gap-3 rounded-2xl border border-slate-200/90 bg-white px-4 py-2.5 text-xs text-slate-700 shadow-2xs dark:border-slate-700 dark:bg-slate-900/80 dark:text-slate-200">
                  <div className="flex items-center gap-2">
                    <span className="h-2 w-2 rounded-full bg-amber-500" />
                    <span>本机检测到上次远程桌面会话仍在后台挂起（当前无实时画面连接）</span>
                  </div>
                  <button
                    disabled={disconnectingIncoming}
                    onClick={() => void handleDisconnectIncoming()}
                    className="inline-flex shrink-0 items-center gap-1 rounded-lg border border-rose-200 bg-rose-50 px-2.5 py-1 text-xs font-semibold text-rose-700 transition hover:bg-rose-100 disabled:opacity-60 dark:border-rose-500/35 dark:bg-rose-500/15 dark:text-rose-300 dark:hover:bg-rose-500/25"
                  >
                    <Power className="h-3.5 w-3.5" />
                    {disconnectingIncoming ? "清理中..." : "结束挂起会话"}
                  </button>
                </div>
              )}

            {/* Incoming Host One-Click Approval Card */}
            {incomingRequests.map((req) => (
              <div
                key={req.request_id}
                className="mb-5 flex items-center justify-between gap-4 rounded-2xl border border-blue-200 bg-blue-50/95 px-4 py-3.5 shadow-sm dark:border-blue-500/40 dark:bg-blue-500/15"
              >
                <div className="flex items-center gap-3">
                  <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-blue-600 text-white">
                    <UserCheck className="h-4 w-4" />
                  </div>
                  <div>
                    <div className="text-sm font-semibold text-slate-900 dark:text-white">
                      「{req.client_name}」请求首次连接本机
                    </div>
                    <div className="text-xs text-slate-600 dark:text-slate-300">
                      来源内网 {req.client_ip} · 点击允许即可免浏览器自动配对
                    </div>
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <button
                    onClick={() => handleDecideIncomingPair(req.request_id, false)}
                    className="rounded-xl border border-slate-300 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-200"
                  >
                    拒绝
                  </button>
                  <button
                    onClick={() => handleDecideIncomingPair(req.request_id, true)}
                    className="rounded-xl bg-blue-600 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-blue-500"
                  >
                    一键允许
                  </button>
                </div>
              </div>
            ))}

            {/* Active Stream Banner */}
            {streamingState.streaming && (
              <div className="mb-5 flex items-center justify-between gap-3 rounded-2xl border border-rose-200/90 bg-rose-50/75 px-4 py-3 text-xs text-slate-800 shadow-2xs dark:border-rose-500/35 dark:bg-rose-500/12 dark:text-slate-100">
                <div className="flex items-center gap-2.5">
                  <span className="h-2 w-2 animate-pulse rounded-full bg-rose-500" />
                  <span>
                    正在远程控制 <strong>{streamingState.host_name}</strong>（{streamingState.host_ip}
                    ）· 顶边条可切屏/切窗口，或点右侧红色按钮立即断开
                  </span>
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <button
                    onClick={() => void openOverlayPreview()}
                    className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-200"
                  >
                    <SlidersHorizontal className="h-3.5 w-3.5" />
                    呼出顶边条
                  </button>
                  <button
                    onClick={handleStopStream}
                    className="inline-flex items-center gap-1.5 rounded-lg bg-rose-600 px-3.5 py-1.5 text-xs font-semibold text-white shadow-xs transition hover:bg-rose-500"
                  >
                    <Power className="h-3.5 w-3.5" />
                    一键断开连接
                  </button>
                </div>
              </div>
            )}

            {/* Incoming P2P Received Files Banner */}
            {receivedFiles.map((file, idx) => (
              <div
                key={`${file.saved_path}-${idx}`}
                className="mb-4 flex items-center justify-between gap-3 rounded-2xl border border-emerald-200 bg-emerald-50/95 px-4 py-3 shadow-sm dark:border-emerald-500/35 dark:bg-emerald-500/15"
              >
                <div className="flex min-w-0 items-center gap-3">
                  <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-emerald-600 text-white">
                    {file.is_folder ? (
                      <Folder className="h-4 w-4" />
                    ) : (
                      <FileCheck2 className="h-4 w-4" />
                    )}
                  </div>
                  <div className="min-w-0">
                    <div className="truncate text-xs font-semibold text-emerald-900 dark:text-emerald-200">
                      {file.is_folder
                        ? `已收到来自「${file.sender_name}」的文件夹：${file.file_name}（共 ${file.item_count ?? 0} 个文件，${formatBytes(file.size_bytes)}）`
                        : `已收到来自「${file.sender_name}」的文件：${file.file_name}（${formatBytes(file.size_bytes)}）`}
                    </div>
                    <div className="mt-0.5 truncate font-mono text-[11px] text-emerald-700/80 dark:text-emerald-300/80">
                      {file.saved_path} · SHA256 已校验
                    </div>
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <button
                    onClick={() => void handleRevealDiagZip(file.saved_path)}
                    className="inline-flex items-center gap-1 rounded-xl bg-emerald-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-emerald-500"
                  >
                    <FolderOpen className="h-3.5 w-3.5" />
                    打开文件夹
                  </button>
                  <button
                    onClick={() =>
                      setReceivedFiles((prev) => prev.filter((_, i) => i !== idx))
                    }
                    title="关闭提示"
                    className="rounded-lg p-1 text-emerald-600/70 hover:bg-emerald-100 dark:text-emerald-300 dark:hover:bg-emerald-500/20"
                  >
                    <X className="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>
            ))}

            {/* Gentle alert banner ONLY when a real blocking issue or LAN-only mode hint exists */}
            {blockingAlert && (
              <div
                className={`mb-5 flex items-center justify-between gap-3 rounded-2xl border px-4 py-3 text-xs ${
                  blockingAlert.tone === "info"
                    ? "border-sky-200 bg-sky-50/90 text-sky-800 dark:border-sky-500/30 dark:bg-sky-500/10 dark:text-sky-200"
                    : "border-amber-200 bg-amber-50/90 text-amber-800 dark:border-amber-500/30 dark:bg-amber-500/10 dark:text-amber-200"
                }`}
              >
                <div className="flex items-center gap-2.5">
                  {blockingAlert.tone === "info" ? (
                    <Network className="h-4 w-4 shrink-0 text-sky-500" />
                  ) : (
                    <AlertTriangle className="h-4 w-4 shrink-0 text-amber-500" />
                  )}
                  <span>{blockingAlert.text}</span>
                </div>
                <button
                  disabled={blockingAlert.actionType === "resume_wan" && resumingWan}
                  onClick={() => {
                    if (blockingAlert.actionType === "diagnostics") {
                      setView("diagnostics");
                    } else if (blockingAlert.actionType === "open_ts_machines") {
                      void openExternalUrl("https://login.tailscale.com/admin/machines").catch(
                        (err) => showToast(String(err), true),
                      );
                    } else if (blockingAlert.actionType === "resume_wan") {
                      setResumingWan(true);
                      void resumeTailscaleUnattended()
                        .then((res) => {
                          showToast(res.detail, !res.resumed && !res.unattended_applied);
                          if (res.needs_login) {
                            setShowWanModal(true);
                          }
                          void refreshAll();
                        })
                        .catch((err) => showToast(String(err), true))
                        .finally(() => setResumingWan(false));
                    } else {
                      setShowWanModal(true);
                    }
                  }}
                  className={`shrink-0 rounded-lg px-2.5 py-1 text-xs font-medium text-white disabled:opacity-60 ${
                    blockingAlert.tone === "info"
                      ? "bg-sky-600 hover:bg-sky-500"
                      : "bg-amber-600 hover:bg-amber-500"
                  }`}
                >
                  {blockingAlert.actionLabel}
                </button>
              </div>
            )}

            {/* Section Header: Minimalist with persistent quick '+' icon + single Host Temp Invite button */}
            <div className="mb-4 flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <h1 className="text-lg font-semibold text-slate-900 dark:text-white">我的设备</h1>
                <span className="rounded-full bg-slate-200/80 px-2 py-0.5 text-xs font-medium text-slate-600 dark:bg-slate-800 dark:text-slate-300">
                  {devices.length}
                </span>
                <button
                  type="button"
                  onClick={() => openUnifiedAddModal("code")}
                  title="添加电脑（输入 8 位连接码或手动填 IP）"
                  className="inline-flex h-6 w-6 items-center justify-center rounded-full border border-slate-200/90 bg-white text-slate-500 shadow-2xs transition hover:border-blue-400 hover:bg-blue-50 hover:text-blue-600 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-400 dark:hover:border-blue-500/60 dark:hover:text-sky-300"
                >
                  <Plus className="h-3.5 w-3.5" />
                </button>
              </div>

              <button
                onClick={() => setShowHostInviteModal(true)}
                title="生成 8 位临时码，邀请别人协助控制本机（断开即失效解绑）"
                className={`inline-flex items-center gap-1.5 rounded-xl border px-3 py-1.5 text-xs font-medium shadow-2xs transition ${
                  activeTempInvite
                    ? "border-indigo-300 bg-indigo-50 text-indigo-700 hover:bg-indigo-100 dark:border-indigo-500/40 dark:bg-indigo-500/20 dark:text-indigo-200"
                    : "border-slate-200 bg-white text-slate-700 hover:border-indigo-300 hover:bg-indigo-50/50 hover:text-indigo-700 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-200 dark:hover:border-indigo-500/40 dark:hover:text-indigo-300"
                }`}
              >
                {activeTempInvite ? (
                  <span className="h-2 w-2 animate-pulse rounded-full bg-indigo-500" />
                ) : (
                  <UserPlus className="h-3.5 w-3.5 text-indigo-500" />
                )}
                <span className="font-semibold">
                  {activeTempInvite ? "临时邀请生效中" : "发起临时邀请"}
                </span>
                <span className="text-[11px] font-normal text-slate-400 dark:text-slate-500">
                  邀请别人协助我
                </span>
              </button>
            </div>

            {/* Device Cards List */}
            {devices.length > 0 && (
              <div className="space-y-3">
                {devices.map((item) => {
                  const preset = presetFromCard(item.card);
                  const ping = pingMap[item.card.tailscale_ip];
                  const isOnline = ping ? ping.reachable : item.online === true;
                  const connKind = ping?.reachable ? ping.connection_kind : item.connectionKind;
                  const isLanHighSpeed =
                    isPrivateLanIpv4(item.card.tailscale_ip) ||
                    connKind === "lan_direct" ||
                    (connKind === "direct_p2p" &&
                      ping?.reachable === true &&
                      ping.latency_ms !== null &&
                      ping.latency_ms <= 3);
                  const localPrimaryDisp =
                    report?.profile.displays.find((d) => d.is_primary) ??
                    report?.profile.displays[0];
                  const adaptiveQuality = computeAdaptiveQualityDisplay(
                    preset,
                    isLanHighSpeed,
                    localPrimaryDisp?.current_width || 1920,
                    localPrimaryDisp?.current_height || 1080,
                  );
                  const isConnecting = connectingIp === item.card.tailscale_ip;
                  const isStreamingThis =
                    streamingState.streaming &&
                    streamingState.host_ip === item.card.tailscale_ip;
                  const isWindowed = Boolean(item.card.prefer_windowed);
                  const isSelf = isSelfIp(item.card.tailscale_ip);
                  const isPwdSaved = hasSavedPeerPwd(item.card.tailscale_ip);
                  const unreadCount = unreadChatMap[item.card.tailscale_ip.trim().toLowerCase()] ?? 0;

                  const statusLabel =
                    ping && ping.reachable
                      ? `${
                          connKind === "lan_direct"
                            ? "局域网直连"
                            : connKind === "direct_p2p"
                              ? "直连"
                              : "中继"
                        } ${ping.latency_ms ?? ""}ms`
                      : item.online === false
                        ? "当前离线"
                        : connKind === "lan_direct"
                          ? "局域网直连"
                          : connKind === "direct_p2p"
                            ? "在线 · 极速直连"
                            : connKind === "derp_relay"
                              ? "在线 · 中继连接"
                              : isOnline
                                ? "在线"
                                : "手动添加";

                  return (
                    <div
                      key={item.card.tailscale_ip}
                      className={`relative flex items-center justify-between gap-3 rounded-2xl border bg-white px-4 py-3.5 shadow-[0_1px_3px_rgba(15,23,42,0.03)] transition hover:shadow-sm dark:bg-slate-900/80 ${
                        isStreamingThis
                          ? "border-rose-300/90 ring-1 ring-rose-200/60 dark:border-rose-500/45 dark:ring-rose-500/20"
                          : "border-slate-200/85 hover:border-blue-300/80 dark:border-slate-800 dark:hover:border-blue-500/40"
                      }`}
                    >
                      <div className="flex min-w-0 items-center gap-3">
                        <div
                          className={`flex h-10 w-10 shrink-0 items-center justify-center rounded-xl ${
                            isStreamingThis
                              ? "bg-rose-50 text-rose-600 dark:bg-rose-500/15 dark:text-rose-400"
                              : isOnline
                                ? "bg-blue-50 text-blue-600 dark:bg-blue-500/15 dark:text-blue-400"
                                : "bg-slate-100 text-slate-400 dark:bg-slate-800 dark:text-slate-500"
                          }`}
                        >
                          {item.card.name.toLowerCase().includes("laptop") ? (
                            <Laptop className="h-5 w-5" />
                          ) : (
                            <Monitor className="h-5 w-5" />
                          )}
                        </div>

                        <div className="min-w-0">
                          <div className="flex items-center gap-2">
                            <span className="truncate text-[15px] font-semibold text-slate-900 dark:text-white">
                              {item.card.name}
                            </span>
                            {isSelf && (
                              <span
                                title="该地址属于当前电脑本机，已禁用连接防止画面套娃"
                                className="inline-flex shrink-0 items-center rounded-full bg-sky-100 px-2 py-0.5 text-[11px] font-semibold text-sky-700 ring-1 ring-sky-200 dark:bg-sky-500/20 dark:text-sky-300 dark:ring-sky-500/35"
                              >
                                本机
                              </span>
                            )}
                            <span
                              className={`inline-flex shrink-0 items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium ${
                                isStreamingThis
                                  ? "bg-rose-50 text-rose-700 dark:bg-rose-500/15 dark:text-rose-300"
                                  : isOnline || isSelf
                                    ? "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300"
                                    : "bg-slate-100 text-slate-500 dark:bg-slate-800 dark:text-slate-400"
                              }`}
                            >
                              <span
                                className={`h-1.5 w-1.5 rounded-full ${
                                  isStreamingThis
                                    ? "animate-pulse bg-rose-500"
                                    : isOnline || isSelf
                                      ? "bg-emerald-500"
                                      : "bg-slate-400"
                                }`}
                              />
                              {isStreamingThis ? "远程控制中" : isSelf ? "当前本机" : statusLabel}
                            </span>
                          </div>
                          <div className="mt-0.5 truncate text-xs text-slate-500 dark:text-slate-400">
                            {item.card.tailscale_ip} ·{" "}
                            {isSelf
                              ? "已防呆锁定，避免自己连接自己造成画面套娃"
                              : isWindowed
                                ? `窗口模式 · ${adaptiveQuality.desc}`
                                : adaptiveQuality.desc}
                          </div>
                        </div>
                      </div>

                      <div className="flex shrink-0 items-center gap-1.5">
                        <div className="flex rounded-xl bg-slate-100 p-0.5 text-[11px] dark:bg-slate-800/90">
                          {(["smooth", "office", "ultra"] as QualityPreset[]).map((key) => (
                            <button
                              key={key}
                              title={
                                adaptiveQuality.autoLanUpgraded && key === "ultra"
                                  ? "局域网极速直连已自动匹配极致画质（切到跨外网时将自动回落超清防卡顿）"
                                  : QUALITY_PRESETS[key].tooltip
                              }
                              onClick={() => handleChangePreset(item, key)}
                              className={`rounded-lg px-2 py-1 font-medium transition ${
                                adaptiveQuality.effectivePreset === key
                                  ? "bg-white text-slate-900 shadow-2xs dark:bg-slate-700 dark:text-white"
                                  : "text-slate-500 hover:text-slate-800 dark:text-slate-400 dark:hover:text-slate-200"
                              }`}
                            >
                              {QUALITY_PRESETS[key].label}
                            </button>
                          ))}
                        </div>

                        {/* Fullscreen / Windowed mode quick switcher */}
                        <div
                          title="切换连接时的显示模式：1:1 全屏 或 可缩放窗口"
                          className="flex rounded-xl bg-slate-100 p-0.5 text-[11px] dark:bg-slate-800/90"
                        >
                          <button
                            onClick={() => void handleToggleWindowed(item, false)}
                            className={`inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition ${
                              !isWindowed
                                ? "bg-white text-slate-900 shadow-2xs dark:bg-slate-700 dark:text-white"
                                : "text-slate-500 hover:text-slate-800 dark:text-slate-400 dark:hover:text-slate-200"
                            }`}
                          >
                            全屏
                          </button>
                          <button
                            onClick={() => void handleToggleWindowed(item, true)}
                            className={`inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition ${
                              isWindowed
                                ? "bg-white text-blue-700 shadow-2xs dark:bg-slate-700 dark:text-sky-300"
                                : "text-slate-500 hover:text-slate-800 dark:text-slate-400 dark:hover:text-slate-200"
                            }`}
                          >
                            窗口
                          </button>
                        </div>

                        <button
                          disabled={isSelf || wakingIp === item.card.tailscale_ip}
                          onClick={() => void handleWakeDevice(item.card)}
                          title={
                            isSelf
                              ? "当前卡片指向本机"
                              : item.card.mac_address
                                ? `远程遥控开机 (${item.card.mac_address})`
                                : "设置 MAC 地址以启用远程开机"
                          }
                          className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-2 text-xs font-medium text-slate-700 shadow-2xs transition hover:border-amber-300 hover:bg-amber-50/50 hover:text-amber-700 disabled:cursor-not-allowed disabled:opacity-45 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:border-amber-500/40 dark:hover:text-amber-300"
                        >
                          <Power
                            className={`h-3.5 w-3.5 ${wakingIp === item.card.tailscale_ip ? "animate-pulse text-amber-500" : ""}`}
                          />
                          {wakingIp === item.card.tailscale_ip ? "唤醒中" : "远程开机"}
                        </button>

                        <button
                          disabled={isSelf}
                          onClick={() => openChatDrawer(item.card.tailscale_ip, item.card.name)}
                          title={
                            isSelf
                              ? "当前卡片指向本机，无需与自己对话"
                              : "打开微信式点对点对话框（直接发文字、多选文件与整个文件夹）"
                          }
                          className="relative inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-2 text-xs font-medium text-slate-700 shadow-2xs transition hover:border-blue-300 hover:bg-blue-50/50 hover:text-blue-700 disabled:cursor-not-allowed disabled:opacity-45 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:border-blue-500/40 dark:hover:text-sky-300"
                        >
                          <MessageSquare className="h-3.5 w-3.5" />
                          对话
                          {unreadCount > 0 && (
                            <span className="absolute -top-1.5 -right-1.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-rose-500 px-1 text-[10px] font-bold text-white shadow-xs">
                              {unreadCount > 99 ? "99+" : unreadCount}
                            </span>
                          )}
                        </button>

                        <button
                          disabled={isSelf}
                          onClick={() => openFileTransferModal(item.card)}
                          title={
                            isSelf
                              ? "当前卡片指向本机，无需向自己传文件"
                              : isPwdSaved
                                ? "打开双栏双向文件互传（已记住密码，可浏览双方磁盘并指定位置互传）"
                                : "打开双栏双向文件互传（支持浏览双方磁盘、指定位置推/拉文件与文件夹）"
                          }
                          className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-2 text-xs font-medium text-slate-700 shadow-2xs transition hover:border-blue-300 hover:bg-blue-50/50 hover:text-blue-700 disabled:cursor-not-allowed disabled:opacity-45 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:border-blue-500/40 dark:hover:text-sky-300"
                        >
                          <Send className="h-3.5 w-3.5" />
                          传文件
                        </button>

                        {isStreamingThis ? (
                          <button
                            onClick={handleStopStream}
                            className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-3.5 py-2 text-xs font-semibold text-white shadow-2xs transition hover:bg-rose-500"
                          >
                            <Power className="h-3.5 w-3.5" />
                            一键断开
                          </button>
                        ) : isSelf ? (
                          <button
                            disabled
                            title="当前卡片指向本机，已禁用连接防止画面套娃"
                            className="inline-flex cursor-not-allowed items-center gap-1.5 rounded-xl bg-slate-100 px-3.5 py-2 text-xs font-semibold text-slate-400 dark:bg-slate-800 dark:text-slate-500"
                          >
                            <Monitor className="h-3.5 w-3.5" />
                            本机
                          </button>
                        ) : (
                          <button
                            onClick={() => handleSmartConnect(item.card)}
                            disabled={isConnecting}
                            className={`inline-flex items-center gap-1.5 rounded-xl px-3.5 py-2 text-xs font-semibold transition disabled:opacity-60 ${
                              isOnline || item.online === null
                                ? "bg-blue-600 text-white shadow-2xs hover:bg-blue-500"
                                : "bg-slate-100 text-slate-600 hover:bg-slate-200 dark:bg-slate-800 dark:text-slate-300 dark:hover:bg-slate-700"
                            }`}
                          >
                            {isConnecting ? (
                              <RefreshCw className="h-3.5 w-3.5 animate-spin" />
                            ) : (
                              <Play className="h-3.5 w-3.5 fill-current" />
                            )}
                            {isConnecting
                              ? downloadProgress && downloadProgress.stage !== "done"
                                ? downloadProgress.stage === "extracting"
                                  ? "解压引擎..."
                                  : downloadProgress.stage === "verifying"
                                    ? "校验引擎..."
                                    : `下载引擎 ${progressPercent}%`
                                : "准备中..."
                              : "连接桌面"}
                          </button>
                        )}

                        <div className="relative">
                          <button
                            onClick={(e) => {
                              e.stopPropagation();
                              setOpenMenuIp((cur) =>
                                cur === item.card.tailscale_ip ? null : item.card.tailscale_ip,
                              );
                            }}
                            title="更多操作"
                            className="rounded-lg p-1.5 text-slate-400 transition hover:bg-slate-100 hover:text-slate-700 dark:hover:bg-slate-800 dark:hover:text-slate-200"
                          >
                            <MoreHorizontal className="h-4 w-4" />
                          </button>

                          {openMenuIp === item.card.tailscale_ip && (
                            <div
                              onClick={(e) => e.stopPropagation()}
                              className="absolute right-0 top-10 z-30 w-44 rounded-xl border border-slate-200 bg-white p-1.5 text-xs shadow-lg dark:border-slate-700 dark:bg-slate-900"
                            >
                                <button
                                  onClick={() => {
                                    setOpenMenuIp(null);
                                    void handleWakeDevice(item.card);
                                  }}
                                  className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-slate-700 hover:bg-slate-100 dark:text-slate-200 dark:hover:bg-slate-800"
                                >
                                  <Power className="h-3.5 w-3.5 text-amber-500" />
                                  远程遥控开机 (WoL)
                                </button>
                                <button
                                  onClick={() => {
                                    setOpenMenuIp(null);
                                    void handlePingDevice(item.card.tailscale_ip);
                                  }}
                                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-slate-700 hover:bg-slate-100 dark:text-slate-200 dark:hover:bg-slate-800"
                              >
                                <Radio className="h-3.5 w-3.5 text-emerald-500" />
                                探测直连延迟
                              </button>
                              <button
                                onClick={() => {
                                  setOpenMenuIp(null);
                                  void handleEmergencyRdp(item.card.tailscale_ip);
                                }}
                                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-slate-700 hover:bg-slate-100 dark:text-slate-200 dark:hover:bg-slate-800"
                              >
                                <TerminalSquare className="h-3.5 w-3.5 text-indigo-500" />
                                应急传文件（RDP）
                              </button>
                              <button
                                onClick={() => {
                                  setOpenMenuIp(null);
                                  void handleManualPair(item.card);
                                }}
                                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-slate-700 hover:bg-slate-100 dark:text-slate-200 dark:hover:bg-slate-800"
                              >
                                <KeyRound className="h-3.5 w-3.5 text-blue-500" />
                                手动重新配对（PIN）
                              </button>
                              {isPwdSaved && (
                                <button
                                  onClick={() => {
                                    setOpenMenuIp(null);
                                    void handleClearSavedPeerPwd(item.card.tailscale_ip);
                                  }}
                                  className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-slate-700 hover:bg-slate-100 dark:text-slate-200 dark:hover:bg-slate-800"
                                >
                                  <Lock className="h-3.5 w-3.5 text-amber-500" />
                                  清除已记住密码
                                </button>
                              )}
                              <button
                                onClick={() => {
                                  setOpenMenuIp(null);
                                  openAddDeviceDialog(item.card);
                                }}
                                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-slate-700 hover:bg-slate-100 dark:text-slate-200 dark:hover:bg-slate-800"
                              >
                                <Pencil className="h-3.5 w-3.5 text-slate-400" />
                                修改备注与设置
                              </button>
                              {item.isManual && (
                                <button
                                  onClick={() => {
                                    setOpenMenuIp(null);
                                    void handleDeleteCard(item.card.tailscale_ip);
                                  }}
                                  className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-rose-600 hover:bg-rose-50 dark:text-rose-400 dark:hover:bg-rose-500/15"
                                >
                                  <Trash2 className="h-3.5 w-3.5" />
                                  移除此卡片
                                </button>
                              )}
                            </div>
                          )}
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}

            {/* Prominent Primary Center Action Block: Universal Add Computer */}
            <button
              type="button"
              onClick={() => openUnifiedAddModal("code")}
              className={`group flex w-full items-center justify-between gap-4 rounded-2xl bg-gradient-to-r from-blue-600 via-blue-600 to-sky-500 px-6 text-left text-white shadow-md shadow-blue-600/20 transition hover:from-blue-500 hover:via-blue-500 hover:to-sky-400 hover:shadow-lg hover:shadow-blue-600/25 active:scale-[0.995] ${
                devices.length === 0 ? "mt-3 py-7" : "mt-5 py-4"
              }`}
            >
              <div className="flex items-center gap-4">
                <div className="flex h-11 w-11 shrink-0 items-center justify-center rounded-2xl bg-white/18 ring-1 ring-white/25 transition group-hover:scale-105 group-hover:bg-white/25">
                  <Plus className="h-6 w-6 stroke-[2.5]" />
                </div>
                <div>
                  <div className="text-base font-bold tracking-tight">添加电脑</div>
                  <div className="mt-0.5 text-xs text-blue-100">
                    输入 8 位连接码，自动识别长期绑定 / 临时协助与局域网、跨外网
                  </div>
                </div>
              </div>
              <span className="hidden shrink-0 items-center gap-1.5 rounded-xl bg-white/15 px-3.5 py-2 text-xs font-semibold ring-1 ring-white/20 backdrop-blur-xs transition group-hover:bg-white/25 sm:inline-flex">
                <Hash className="h-3.5 w-3.5" />
                8 位码 / IP
              </span>
            </button>

            <p className="mt-3.5 text-center text-xs text-slate-400 dark:text-slate-500">
              点击「连接桌面」自动免密直连，同步声音、双向剪贴板（Ctrl+C / V），并在对端就绪时自动开麦、断开自动关麦。
            </p>
            {audioEnv?.playback_hijacked_by && (
              <div className="mt-3 flex items-center justify-between gap-3 rounded-xl border border-amber-200/90 bg-amber-50/85 px-3.5 py-2 text-xs text-amber-800 dark:border-amber-500/30 dark:bg-amber-500/10 dark:text-amber-200">
                <span>
                  {audioEnv.playback_hijacked_by.toLowerCase().includes("cable")
                    ? `检测到本机默认扬声器被设为「${audioEnv.playback_hijacked_by}」，这会导致远程回声或串音，请切回真实扬声器。`
                    : `检测到本机默认声音输出为「${audioEnv.playback_hijacked_by}」，远程播放视频可能无声，建议切回真实扬声器或显示器音频。`}
                </span>
                <div className="flex shrink-0 items-center gap-1.5">
                  <button
                    type="button"
                    disabled={fixingAudioRouting}
                    onClick={async () => {
                      setFixingAudioRouting(true);
                      try {
                        const msg = await fixLocalAudioRouting();
                        const refreshed = await getLocalAudioStatus().catch(() => null);
                        if (refreshed) setAudioEnv(refreshed);
                        showToast(msg);
                      } catch (err) {
                        showToast(String(err), true);
                      } finally {
                        setFixingAudioRouting(false);
                      }
                    }}
                    className="whitespace-nowrap rounded-lg bg-amber-600 px-2.5 py-1 text-[11px] font-semibold text-white hover:bg-amber-500 disabled:opacity-60"
                  >
                    {fixingAudioRouting ? "修正中..." : "一键修正"}
                  </button>
                  <button
                    type="button"
                    onClick={() => void openWindowsSoundSettings()}
                    className="whitespace-nowrap rounded-lg border border-amber-300 bg-white/80 px-2 py-1 text-[11px] font-medium text-amber-800 hover:bg-white dark:border-amber-500/40 dark:bg-transparent dark:text-amber-200"
                  >
                    手动切换
                  </button>
                </div>
              </div>
            )}
          </div>
        ) : (
          /* Diagnostics Page */
          <div className="mx-auto max-w-3xl space-y-5 px-6 py-6">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="min-w-0">
                <h1 className="text-lg font-semibold text-slate-900 dark:text-white">
                  高级设置与底层诊断
                </h1>
                <p className="mt-0.5 text-xs text-slate-500 dark:text-slate-400">
                  以下底层防坑参数均由系统自动维护，仅在排查网络或画质异常时查看即可
                </p>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <button
                  onClick={handleToggleOverlay}
                  className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-200"
                >
                  <SlidersHorizontal className="h-3.5 w-3.5 shrink-0" />
                  {overlayVisible ? "关闭顶边条预览" : "顶边条样式预览"}
                </button>
                <button
                  onClick={handleExportDiagZip}
                  disabled={exportingDiag}
                  className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-xl bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500 disabled:opacity-60"
                >
                  <FolderArchive className="h-3.5 w-3.5 shrink-0" />
                  {exportingDiag ? "打包脱敏中..." : "导出脱敏诊断 ZIP"}
                </button>
                <button
                  onClick={refreshAll}
                  className="inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-200"
                >
                  <RefreshCw className={`h-3.5 w-3.5 shrink-0 ${loading ? "animate-spin" : ""}`} />
                  重新检测
                </button>
              </div>
            </div>

            {/* System Tray Resident Mode & Windows Auto-Start Card */}
            <div className="rounded-2xl border border-slate-200/85 bg-white p-5 shadow-2xs dark:border-slate-800 dark:bg-slate-900/80">
              <div className="mb-3 flex flex-wrap items-center justify-between gap-3">
                <div className="flex items-center gap-2">
                  <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl bg-emerald-50 text-emerald-600 dark:bg-emerald-500/15 dark:text-emerald-400">
                    <Power className="h-4 w-4" />
                  </div>
                  <div>
                    <div className="flex flex-wrap items-center gap-2">
                      <h2 className="text-sm font-semibold text-slate-900 dark:text-white">
                        托盘常驻与开机静默自启
                      </h2>
                      {minimizeToTrayOnClose && (
                        <span className="rounded-full bg-emerald-50 px-2 py-0.5 text-[11px] font-medium text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                          托盘常驻中
                        </span>
                      )}
                      {autoStartStatus?.enabled && (
                        <span className="rounded-full bg-blue-50 px-2 py-0.5 text-[11px] font-medium text-blue-700 dark:bg-blue-500/15 dark:text-sky-300">
                          开机自启已启用
                        </span>
                      )}
                    </div>
                    <p className="text-[11px] text-slate-500 dark:text-slate-400">
                      保持办公室电脑重启或关闭窗口后仍在线待机，远程传文件、剪贴板、虚拟麦克风与 8 位码配对随时可用
                    </p>
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => void quitFineDeskApp().catch(() => {})}
                  className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-xl border border-rose-200 bg-rose-50/70 px-2.5 py-1.5 text-xs font-medium text-rose-700 transition hover:bg-rose-100 dark:border-rose-500/30 dark:bg-rose-500/10 dark:text-rose-300 dark:hover:bg-rose-500/20"
                >
                  <Power className="h-3 w-3" />
                  彻底退出 FineDesk
                </button>
              </div>

              <div className="space-y-2.5 text-xs">
                <div className="flex items-center justify-between gap-3 rounded-xl border border-slate-200/80 bg-slate-50/70 px-3.5 py-2.5 dark:border-slate-800 dark:bg-slate-800/50">
                  <div>
                    <div className="font-medium text-slate-800 dark:text-slate-100">
                      关闭窗口时最小化到右下角系统托盘（推荐开启）
                    </div>
                    <div className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
                      点击右上角 × 收起到托盘继续后台服务；左键托盘图标或双击桌面快捷方式可立即唤回主界面，右键托盘可彻底退出。
                    </div>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={minimizeToTrayOnClose}
                    onClick={async () => {
                      const next = !minimizeToTrayOnClose;
                      setMinimizeToTrayOnCloseState(next);
                      try {
                        const saved = await setMinimizeToTrayOnClose(next);
                        setMinimizeToTrayOnCloseState(saved.minimize_to_tray_on_close);
                        showToast(
                          saved.minimize_to_tray_on_close
                            ? "已开启：关闭窗口时收起到系统托盘继续常驻"
                            : "已关闭：点击窗口 × 将直接退出 FineDesk",
                        );
                      } catch (err) {
                        setMinimizeToTrayOnCloseState(!next);
                        showToast(String(err), true);
                      }
                    }}
                    className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
                      minimizeToTrayOnClose
                        ? "bg-emerald-500"
                        : "bg-slate-300 dark:bg-slate-700"
                    }`}
                  >
                    <span
                      className={`inline-block h-4 w-4 transform rounded-full bg-white shadow-xs transition-transform ${
                        minimizeToTrayOnClose ? "translate-x-6" : "translate-x-1"
                      }`}
                    />
                  </button>
                </div>

                <div className="flex items-center justify-between gap-3 rounded-xl border border-slate-200/80 bg-slate-50/70 px-3.5 py-2.5 dark:border-slate-800 dark:bg-slate-800/50">
                  <div className="min-w-0">
                    <div className="font-medium text-slate-800 dark:text-slate-100">
                      Windows 开机静默自启（后台驻留托盘 · 免管理员弹窗）
                    </div>
                    <div className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
                      开机登录后自动以 <code className="font-mono">--minimized</code> 静默启动到右下角托盘（不弹主界面），适合办公室无人值守主机。
                    </div>
                    {autoStartStatus?.enabled && autoStartStatus.blocked_by_task_manager && (
                      <div className="mt-1.5 flex flex-wrap items-center gap-2 text-[11px] text-amber-600 dark:text-amber-400">
                        <span>检测到 Windows 任务管理器「启动应用」曾禁用 FineDesk，重启不会自启</span>
                        <button
                          type="button"
                          disabled={togglingAutoStart}
                          onClick={async () => {
                            setTogglingAutoStart(true);
                            try {
                              const st = await setWindowsAutostart(true, true);
                              setAutoStartStatus(st);
                              showToast("已解除 Windows 启动项禁用并恢复开机静默自启");
                            } catch (err) {
                              showToast(String(err), true);
                            } finally {
                              setTogglingAutoStart(false);
                            }
                          }}
                          className="rounded-lg bg-amber-600 px-2 py-0.5 font-semibold text-white hover:bg-amber-500 disabled:opacity-60"
                        >
                          一键恢复
                        </button>
                      </div>
                    )}
                    {autoStartStatus?.enabled && !autoStartStatus.matches_current_exe && (
                      <div className="mt-1.5 flex flex-wrap items-center gap-2 text-[11px] text-amber-600 dark:text-amber-400">
                        <span>
                          当前启动项指向其他路径：{autoStartStatus.registered_command}
                        </span>
                        <button
                          type="button"
                          disabled={togglingAutoStart}
                          onClick={async () => {
                            setTogglingAutoStart(true);
                            try {
                              const st = await setWindowsAutostart(true, true);
                              setAutoStartStatus(st);
                              showToast("已将开机自启更新为当前 FineDesk 路径");
                            } catch (err) {
                              showToast(String(err), true);
                            } finally {
                              setTogglingAutoStart(false);
                            }
                          }}
                          className="rounded-lg bg-amber-600 px-2 py-0.5 font-semibold text-white hover:bg-amber-500 disabled:opacity-60"
                        >
                          更新为当前路径
                        </button>
                      </div>
                    )}
                  </div>
                  <button
                    type="button"
                    role="switch"
                    disabled={togglingAutoStart}
                    aria-checked={Boolean(autoStartStatus?.enabled)}
                    onClick={async () => {
                      const next = !autoStartStatus?.enabled;
                      setTogglingAutoStart(true);
                      try {
                        const st = await setWindowsAutostart(next, true);
                        setAutoStartStatus(st);
                        showToast(
                          st.enabled
                            ? "已开启 Windows 开机静默自启（重启后自动驻留托盘）"
                            : "已关闭 Windows 开机自启",
                        );
                      } catch (err) {
                        showToast(String(err), true);
                      } finally {
                        setTogglingAutoStart(false);
                      }
                    }}
                    className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors disabled:opacity-60 ${
                      autoStartStatus?.enabled
                        ? "bg-emerald-500"
                        : "bg-slate-300 dark:bg-slate-700"
                    }`}
                  >
                    <span
                      className={`inline-block h-4 w-4 transform rounded-full bg-white shadow-xs transition-transform ${
                        autoStartStatus?.enabled ? "translate-x-6" : "translate-x-1"
                      }`}
                    />
                  </button>
                </div>
              </div>
            </div>

            {/* R1: Windows Session 0 Pre-Login Daemon Service Guard */}
            <DaemonServiceCard
              darkMode={darkMode}
              onShowToast={showToast}
              onStatusChanged={() => {
                void getWindowsAutostartStatus()
                  .then(setAutoStartStatus)
                  .catch(() => {});
              }}
            />

            {/* Host Auto-Mute During Remote Session Card */}
            <div className="rounded-2xl border border-slate-200/85 bg-white p-5 shadow-2xs dark:border-slate-800 dark:bg-slate-900/80">
              <div className="mb-3 flex flex-wrap items-center justify-between gap-3">
                <div className="flex items-center gap-2">
                  <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl bg-indigo-50 text-indigo-600 dark:bg-indigo-500/15 dark:text-indigo-400">
                    <VolumeX className="h-4 w-4" />
                  </div>
                  <div>
                    <div className="flex flex-wrap items-center gap-2">
                      <h2 className="text-sm font-semibold text-slate-900 dark:text-white">
                        宿主机远控自动静音（防止办公室外放）
                      </h2>
                      {hostMuteStatus?.active_mode === "virtual_sink" ? (
                        <span className="rounded-full bg-emerald-50 px-2 py-0.5 text-[11px] font-medium text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                          已开启
                        </span>
                      ) : hostMuteStatus?.active_mode === "steam_auto" ? (
                        <span className="rounded-full bg-emerald-50 px-2 py-0.5 text-[11px] font-medium text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                          已自动生效（Steam 虚拟音箱）
                        </span>
                      ) : hostMuteStatus?.active_mode === "invalid_sink" ? (
                        <span className="rounded-full bg-amber-50 px-2 py-0.5 text-[11px] font-medium text-amber-700 dark:bg-amber-500/15 dark:text-amber-300">
                          原静音通道失效
                        </span>
                      ) : (
                        <span className="rounded-full bg-slate-100 px-2 py-0.5 text-[11px] font-medium text-slate-600 dark:bg-slate-800 dark:text-slate-300">
                          未开启
                        </span>
                      )}
                    </div>
                    <p className="text-[11px] text-slate-500 dark:text-slate-400">
                      远程连入本机时自动把系统播放切至静默音频口（物理音箱不出声，仅远端听到声音），断开后自动切回原扬声器，无需安装 Steam
                    </p>
                  </div>
                </div>
                <button
                  type="button"
                  disabled={updatingHostMute}
                  onClick={() =>
                    void getHostMuteStatus()
                      .then((st) => {
                        setHostMuteStatus(st);
                        if (st.configured_virtual_sink) {
                          const hit = st.candidates.find(
                            (c) =>
                              c.safe_for_mute_sink &&
                              c.device_id.toLowerCase() ===
                                st.configured_virtual_sink?.toLowerCase(),
                          );
                          if (hit) setSelectedMuteSinkId(hit.device_id);
                        } else if (st.recommended_sink_id) {
                          setSelectedMuteSinkId(st.recommended_sink_id);
                        }
                      })
                      .catch(() => {})
                  }
                  className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-600 hover:bg-slate-50 disabled:opacity-60 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300"
                >
                  <RefreshCw className="h-3 w-3" />
                  刷新音频口
                </button>
              </div>

              <div className="space-y-2.5 text-xs">
                <div className="flex items-center justify-between gap-3 rounded-xl border border-slate-200/80 bg-slate-50/70 px-3.5 py-2.5 dark:border-slate-800 dark:bg-slate-800/50">
                  <div className="min-w-0">
                    <div className="font-medium text-slate-800 dark:text-slate-100">
                      远控连入时自动静音本机物理音箱
                    </div>
                    <div className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
                      {hostMuteStatus?.active_mode === "virtual_sink" &&
                      hostMuteStatus.configured_sink_name
                        ? `当前静音通道：${hostMuteStatus.configured_sink_name}（断开远程自动恢复原默认音箱）。`
                        : hostMuteStatus?.recommended_sink_name
                          ? `推荐静音通道：${hostMuteStatus.recommended_sink_name}。切换后会自动重启本机被控引擎（约 15 秒）。`
                          : "未检测到空闲光纤/数字口，可在下方手动选择未接音箱的输出口。切换后会自动重启被控引擎（约 15 秒）。"}
                    </div>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    disabled={updatingHostMute || !hostMuteStatus?.sunshine_installed}
                    aria-checked={Boolean(hostMuteStatus?.enabled)}
                    onClick={async () => {
                      const nextEnabled = !(hostMuteStatus?.active_mode === "virtual_sink");
                      setUpdatingHostMute(true);
                      try {
                        const updated = await setHostAutoMute(
                          nextEnabled,
                          nextEnabled ? selectedMuteSinkId || null : null,
                        );
                        setHostMuteStatus(updated);
                        if (updated.configured_virtual_sink) {
                          setSelectedMuteSinkId(updated.configured_virtual_sink);
                        }
                        showToast(
                          nextEnabled
                            ? `已开启宿主机远控自动静音（通道：${updated.configured_sink_name ?? "已绑定"}），被控引擎已重启就绪`
                            : "已关闭宿主机远控自动静音，被控引擎已重启就绪",
                        );
                      } catch (err) {
                        showToast(String(err), true);
                      } finally {
                        setUpdatingHostMute(false);
                      }
                    }}
                    className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors disabled:opacity-60 ${
                      hostMuteStatus?.enabled
                        ? "bg-emerald-500"
                        : "bg-slate-300 dark:bg-slate-700"
                    }`}
                  >
                    <span
                      className={`inline-block h-4 w-4 transform rounded-full bg-white shadow-xs transition-transform ${
                        hostMuteStatus?.enabled ? "translate-x-6" : "translate-x-1"
                      }`}
                    />
                  </button>
                </div>

                {hostMuteStatus && hostMuteStatus.candidates.length > 0 && (
                  <div className="flex flex-wrap items-center gap-2 rounded-xl border border-slate-200/80 bg-slate-50/70 px-3.5 py-2.5 dark:border-slate-800 dark:bg-slate-800/50">
                    <span className="shrink-0 text-[11px] font-medium text-slate-600 dark:text-slate-300">
                      静默输出通道：
                    </span>
                    <select
                      value={selectedMuteSinkId}
                      disabled={updatingHostMute}
                      onChange={(e) => setSelectedMuteSinkId(e.target.value)}
                      className="min-w-[240px] flex-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs text-slate-800 outline-none focus:border-blue-500 disabled:opacity-60 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-100"
                    >
                      {!selectedMuteSinkId && (
                        <option value="">请选择一个未接外放音箱的静音输出口...</option>
                      )}
                      {hostMuteStatus.candidates.map((cand) => {
                        const tag =
                          cand.category === "recommended_virtual" ||
                          cand.category === "recommended_digital"
                            ? "[推荐]"
                            : cand.category === "candidate_monitor"
                              ? cand.recommended
                                ? "[推荐·显示器]"
                                : "[可选·显示器]"
                              : cand.category === "blocked_loopback"
                                ? "[禁止·防回声]"
                                : cand.category === "blocked_hijack"
                                  ? "[禁止·第三方声卡]"
                                  : cand.is_default
                                    ? "[当前默认音箱]"
                                    : "[物理设备·慎选]";
                        return (
                          <option
                            key={cand.device_id}
                            value={cand.device_id}
                            disabled={!cand.safe_for_mute_sink}
                          >
                            {`${tag} ${cand.friendly_name}`}
                          </option>
                        );
                      })}
                    </select>
                    {hostMuteStatus.active_mode === "virtual_sink" &&
                      selectedMuteSinkId &&
                      selectedMuteSinkId.toLowerCase() !==
                        hostMuteStatus.configured_virtual_sink?.toLowerCase() && (
                        <button
                          type="button"
                          disabled={updatingHostMute}
                          onClick={async () => {
                            setUpdatingHostMute(true);
                            try {
                              const updated = await setHostAutoMute(true, selectedMuteSinkId);
                              setHostMuteStatus(updated);
                              showToast(
                                `已切换静音通道为「${updated.configured_sink_name ?? "新通道"}」并重启就绪`,
                              );
                            } catch (err) {
                              showToast(String(err), true);
                            } finally {
                              setUpdatingHostMute(false);
                            }
                          }}
                          className="shrink-0 rounded-lg bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-blue-500 disabled:opacity-60"
                        >
                          应用该通道
                        </button>
                      )}
                  </div>
                )}

                {updatingHostMute && (
                  <div className="flex items-center gap-2 rounded-xl border border-blue-200 bg-blue-50/80 px-3.5 py-2 text-[11px] font-medium text-blue-700 dark:border-blue-500/30 dark:bg-blue-500/10 dark:text-sky-300">
                    <RefreshCw className="h-3.5 w-3.5 animate-spin shrink-0" />
                    正在保存宿主机静音配置并重启本机被控引擎（约 15 秒，请稍候）...
                  </div>
                )}

                {hostMuteStatus?.configured_sink_unsafe && (
                  <div className="rounded-xl border border-amber-200 bg-amber-50/80 px-3.5 py-2 text-[11px] text-amber-800 dark:border-amber-500/30 dark:bg-amber-500/10 dark:text-amber-300">
                    警告：当前配置文件里的 <code className="font-mono">virtual_sink</code> 指向了虚拟麦克风或高风险通道，会导致回声串音，请重新选择推荐的静默输出口并开启覆盖。
                  </div>
                )}
              </div>
            </div>

            {/* Route A: Real Virtual Microphone & Sound Hijack Diagnostics Card */}
            <div className="rounded-2xl border border-slate-200/85 bg-white p-5 shadow-2xs dark:border-slate-800 dark:bg-slate-900/80">
              <div className="mb-3 flex items-center justify-between gap-3">
                <div className="flex items-center gap-2">
                  <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl bg-blue-50 text-blue-600 dark:bg-blue-500/15 dark:text-sky-400">
                    <Mic className="h-4 w-4" />
                  </div>
                  <div>
                    <h2 className="text-sm font-semibold text-slate-900 dark:text-white">
                      双向音频与实时虚拟麦克风（方案 A）
                    </h2>
                    <p className="text-[11px] text-slate-500 dark:text-slate-400">
                      在被控机安装免费微软签名虚拟声卡（VB-CABLE）后，远程连上自动开麦直通聊天框小话筒与微信语音，断开自动关麦
                    </p>
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => void getLocalAudioStatus().then(setAudioEnv).catch(() => {})}
                  className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-600 hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300"
                >
                  <RefreshCw className="h-3 w-3" />
                  刷新音频状态
                </button>
              </div>

              <div className="grid grid-cols-1 gap-2.5 text-xs sm:grid-cols-2">
                <div className="rounded-xl border border-slate-200/80 bg-slate-50/70 p-3 dark:border-slate-800 dark:bg-slate-800/50">
                  <div className="text-[11px] text-slate-500 dark:text-slate-400">
                    本机默认播放设备（决定远程能否听到声音）
                  </div>
                  <div className="mt-1 font-medium text-slate-900 dark:text-white">
                    {audioEnv?.default_playback_name ?? "未检测到"}
                  </div>
                  {audioEnv?.playback_hijacked_by && (
                    <div className="mt-1.5 text-[11px] text-amber-600 dark:text-amber-400">
                      {audioEnv.playback_hijacked_by.toLowerCase().includes("cable")
                        ? "警告：默认扬声器不能设为 CABLE Input（会导致回声和串音），请点下方「一键修正」切回物理扬声器。"
                        : "警告：当前被第三方虚拟声卡劫持，可能导致远程看视频无声，建议切回物理扬声器或显示器音频。"}
                    </div>
                  )}
                </div>

                <div className="rounded-xl border border-slate-200/80 bg-slate-50/70 p-3 dark:border-slate-800 dark:bg-slate-800/50">
                  <div className="text-[11px] text-slate-500 dark:text-slate-400">
                    虚拟麦克风驱动状态（被控机需安装一次）
                  </div>
                  <div className="mt-1 flex items-center gap-1.5 font-medium text-slate-900 dark:text-white">
                    <span
                      className={`h-2 w-2 rounded-full ${
                        audioEnv?.virtual_mic_ready ? "bg-emerald-500" : "bg-amber-400"
                      }`}
                    />
                    {audioEnv?.virtual_mic_ready
                      ? `已就绪（${audioEnv.virtual_mic_capture_name ?? "CABLE Output"}）`
                      : "尚未安装 VB-CABLE 虚拟声卡"}
                  </div>
                  <div className="mt-1 text-[11px] text-slate-500 dark:text-slate-400">
                    当前默认麦克风：{audioEnv?.default_capture_name ?? "未检测到"}
                    {audioEnv?.virtual_mic_ready && !audioEnv.default_mic_is_virtual && (
                      <span className="ml-1 text-emerald-600 dark:text-emerald-400">
                        （远程开麦时将自动临时切至 CABLE Output，断开自动恢复）
                      </span>
                    )}
                  </div>
                  {audioEnv?.default_mic_is_virtual && !incomingSession?.active_streaming && (
                    <div className="mt-1.5 text-[11px] text-amber-600 dark:text-amber-400">
                      提示：当前默认麦克风停留在虚拟麦（{audioEnv.default_capture_name ?? "CABLE Output"}），本机直接点微信/语音输入将无声；请点下方「一键恢复物理扬声器 / 麦克风」切回实体麦。
                    </div>
                  )}
                </div>
              </div>

              {/* Auto-Enable Mic on Connect Preference Toggle */}
              <div className="mt-3 flex items-center justify-between gap-3 rounded-xl border border-slate-200/80 bg-slate-50/70 px-3.5 py-2.5 text-xs dark:border-slate-800 dark:bg-slate-800/50">
                <div>
                  <div className="font-medium text-slate-800 dark:text-slate-100">
                    连上自动开麦、断开自动关麦（主控端默认生效）
                  </div>
                  <div className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
                    连接到已安装 VB-CABLE 的被控机时自动打通本机麦克风，可直接点击远程聊天框小话筒说话；若对端未装驱动则静默跳过。
                  </div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={autoEnableMicOnConnect}
                  onClick={async () => {
                    const next = !autoEnableMicOnConnect;
                    setAutoEnableMicOnConnectState(next);
                    try {
                      const saved = await setAutoEnableMicOnConnect(next);
                      setAutoEnableMicOnConnectState(saved.auto_enable_mic_on_connect);
                      showToast(
                        saved.auto_enable_mic_on_connect
                          ? "已开启：连上远程自动开麦、断开自动关麦"
                          : "已关闭自动开麦（仍可随时在顶边条或按 Ctrl+Alt+Shift+M 手动开麦）",
                      );
                    } catch (err) {
                      setAutoEnableMicOnConnectState(!next);
                      showToast(String(err), true);
                    }
                  }}
                  className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
                    autoEnableMicOnConnect
                      ? "bg-emerald-500"
                      : "bg-slate-300 dark:bg-slate-700"
                  }`}
                >
                  <span
                    className={`inline-block h-4 w-4 transform rounded-full bg-white shadow-xs transition-transform ${
                      autoEnableMicOnConnect ? "translate-x-6" : "translate-x-1"
                    }`}
                  />
                </button>
              </div>

              <div className="mt-3 flex flex-wrap items-center gap-2">
                {!audioEnv?.virtual_mic_ready && (
                  <button
                    type="button"
                    disabled={installingVbCable}
                    onClick={async () => {
                      setInstallingVbCable(true);
                      try {
                        const msg = await installVbcableVirtualMic();
                        showToast(msg);
                      } catch (err) {
                        showToast(String(err), true);
                      } finally {
                        setInstallingVbCable(false);
                      }
                    }}
                    className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500 disabled:opacity-60"
                  >
                    <Mic className="h-3.5 w-3.5" />
                    {installingVbCable
                      ? "正在准备并启动 VB-CABLE 安装向导..."
                      : "一键安装免费虚拟麦克风（VB-CABLE）"}
                  </button>
                )}
                {(audioEnv?.playback_hijacked_by ||
                  (audioEnv?.default_mic_is_virtual && !incomingSession?.active_streaming)) && (
                  <button
                    type="button"
                    disabled={fixingAudioRouting}
                    onClick={async () => {
                      setFixingAudioRouting(true);
                      try {
                        const msg = await fixLocalAudioRouting();
                        const refreshed = await getLocalAudioStatus().catch(() => null);
                        if (refreshed) setAudioEnv(refreshed);
                        showToast(msg);
                      } catch (err) {
                        showToast(String(err), true);
                      } finally {
                        setFixingAudioRouting(false);
                      }
                    }}
                    className="inline-flex items-center gap-1.5 rounded-xl bg-amber-600 px-3.5 py-2 text-xs font-semibold text-white shadow-2xs transition hover:bg-amber-500 disabled:opacity-60"
                  >
                    <Sparkles className="h-3.5 w-3.5" />
                    {fixingAudioRouting ? "正在自动恢复..." : "一键恢复物理扬声器 / 麦克风"}
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => void openWindowsSoundSettings()}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  打开系统声音设置（切换扬声器/麦克风）
                </button>
              </div>
            </div>

            {diagExportResult && (
              <div className="flex items-center justify-between gap-3 rounded-2xl border border-emerald-200 bg-emerald-50/85 p-3.5 text-xs dark:border-emerald-500/30 dark:bg-emerald-500/10">
                <div className="min-w-0">
                  <div className="font-semibold text-emerald-800 dark:text-emerald-300">
                    脱敏诊断日志已导出（含 {diagExportResult.included_files.length} 个文件 · 已自动剥离{" "}
                    {diagExportResult.redacted_entries_count} 项凭据/证书）
                  </div>
                  <div className="mt-0.5 truncate font-mono text-[11px] text-emerald-700/80 dark:text-emerald-400/80">
                    {diagExportResult.zip_path}
                  </div>
                </div>
                <button
                  onClick={() => void handleRevealDiagZip(diagExportResult.zip_path)}
                  className="inline-flex shrink-0 items-center gap-1 rounded-xl bg-emerald-600 px-3 py-1.5 font-semibold text-white hover:bg-emerald-500"
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  打开文件夹
                </button>
              </div>
            )}

            <div className="flex items-center justify-between gap-4 rounded-2xl border border-slate-200/85 bg-white p-4 dark:border-slate-800 dark:bg-slate-900/70">
              <div>
                <div className="flex items-center gap-2 text-sm font-semibold text-slate-900 dark:text-white">
                  <span>后台静默模式（隐藏引擎托盘图标）</span>
                  {engineTrayStatus?.all_hidden ? (
                    <span className="rounded-full bg-emerald-50 px-2 py-0.5 text-[11px] font-medium text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                      已隐藏
                    </span>
                  ) : (
                    <span className="rounded-full bg-amber-50 px-2 py-0.5 text-[11px] font-medium text-amber-700 dark:bg-amber-500/15 dark:text-amber-300">
                      检测到托盘图标
                    </span>
                  )}
                </div>
                <div className="mt-0.5 text-xs text-slate-500 dark:text-slate-400">
                  {engineTrayStatus?.all_hidden
                    ? "被控引擎与跨网私网均以纯后台系统服务运行，任务栏托盘零冗余图标。"
                    : "可一键隐藏右下角第三方引擎托盘图标，仅保留后台服务静默运行，不影响远程与跨网连接。"}
                </div>
              </div>
              <button
                disabled={applyingSilentMode || Boolean(engineTrayStatus?.all_hidden)}
                onClick={() => void handleApplySilentEngineMode()}
                className="shrink-0 rounded-xl bg-blue-600 px-3.5 py-1.5 text-xs font-semibold text-white transition hover:bg-blue-500 disabled:bg-slate-100 disabled:text-slate-400 dark:disabled:bg-slate-800 dark:disabled:text-slate-500"
              >
                {applyingSilentMode
                  ? "正在应用中..."
                  : engineTrayStatus?.all_hidden
                    ? "已全静默"
                    : "一键隐藏引擎托盘"}
              </button>
            </div>

            {/* P0: Zero-Knowledge 8-Digit Blind Mailbox Configuration Card */}
            <div className="rounded-2xl border border-slate-200/85 bg-white p-4 dark:border-slate-800 dark:bg-slate-900/70">
              <div className="flex items-start justify-between gap-3">
                <div>
                  <div className="flex items-center gap-2 text-sm font-semibold text-slate-900 dark:text-white">
                    <Server className="h-4 w-4 text-blue-600" />
                    <span>8 位短码零知识盲信箱（免微信传长码）</span>
                    {relaySettings.relay_url ? (
                      <span className="rounded-full bg-emerald-50 px-2 py-0.5 text-[11px] font-medium text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                        已启用
                      </span>
                    ) : (
                      <span className="rounded-full bg-slate-100 px-2 py-0.5 text-[11px] font-medium text-slate-500 dark:bg-slate-800 dark:text-slate-400">
                        未配置（离线长码可用）
                      </span>
                    )}
                  </div>
                  <p className="mt-0.5 text-xs text-slate-500 dark:text-slate-400">
                    仅暂存本地 Argon2id + AES-256-GCM 加密后的 ≤ 2 KB 密文（阅后即焚、不碰画面流量），支持自建 Cloudflare Worker、腾讯云 EdgeOne 或国内轻量机（源码见 <code className="font-mono">server/finedesk-relay/</code>）。
                  </p>
                </div>
              </div>

              <div className="mt-3 flex flex-wrap items-center gap-2 text-xs">
                <input
                  value={relayUrlDraft}
                  onChange={(e) => setRelayUrlDraft(e.target.value)}
                  placeholder="https://relay.你的域名.com 或 http://服务器IP:8787"
                  className="min-w-[240px] flex-1 rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 font-mono text-xs outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                />
                <select
                  value={relayTtlDraft}
                  onChange={(e) => setRelayTtlDraft(Number(e.target.value))}
                  className="rounded-xl border border-slate-200 bg-slate-50 px-2.5 py-2 text-xs text-slate-700 outline-none dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
                >
                  <option value={180}>3 分钟过期</option>
                  <option value={300}>5 分钟过期（推荐）</option>
                  <option value={600}>10 分钟过期</option>
                </select>
                <button
                  type="button"
                  disabled={testingRelay || savingRelay}
                  onClick={() => void handleTestRelayOnly()}
                  className="rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
                >
                  {testingRelay ? "测试中..." : "测试连通性"}
                </button>
                <button
                  type="button"
                  disabled={testingRelay || savingRelay}
                  onClick={() => void handleSaveRelayConfig(relayUrlDraft, relayTtlDraft, false)}
                  className="rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-500 disabled:opacity-50"
                >
                  {savingRelay ? "保存中..." : "保存配置"}
                </button>
              </div>

              {relayHealth && relayHealth.reachable && (
                <p className="mt-2 text-xs text-emerald-600 dark:text-emerald-400">
                  ✓ {relayHealth.detail}（协议 v{relayHealth.version ?? 1}）
                </p>
              )}
              {relayConfigError && (
                <p className="mt-2 text-xs text-rose-500">{relayConfigError}</p>
              )}
            </div>

            <div className="flex items-center justify-between rounded-2xl border border-slate-200/85 bg-white p-4 dark:border-slate-800 dark:bg-slate-900/70">
              <div>
                <div className="text-sm font-semibold text-slate-900 dark:text-white">
                  主控端超清画面引擎（内置 {runtimeStatus?.locked_version ?? "v6.2.0"}）
                </div>
                <div className="mt-0.5 text-xs text-slate-500 dark:text-slate-400">
                  {runtimeStatus?.ready
                    ? `已静默就绪 · ${runtimeStatus.runtime_dir}`
                    : "首次点击连接电脑时会自动静默校验解压或下载"}
                </div>
              </div>
              <button
                onClick={() => {
                  setRuntimeError(null);
                  setShowRuntimeModal(true);
                }}
                className="rounded-xl border border-slate-200 bg-slate-50 px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
              >
                {runtimeStatus?.ready ? "重新导入" : "手动部署"}
              </button>
            </div>

            {report && (
              <>
                <div className="space-y-2.5">
                  {report.items.map((item) => (
                    <div
                      key={item.id}
                      className="rounded-2xl border border-slate-200/85 bg-white p-4 dark:border-slate-800 dark:bg-slate-900/70"
                    >
                      <div className="flex items-start gap-3">
                        <div className="mt-0.5">
                          <SeverityIcon severity={item.severity} />
                        </div>
                        <div className="min-w-0 flex-1">
                          <div className="text-sm font-semibold text-slate-900 dark:text-white">
                            {item.title}
                          </div>
                          <div className="mt-0.5 text-xs font-medium text-slate-700 dark:text-slate-300">
                            {item.summary}
                          </div>
                          <p className="mt-1 text-xs leading-relaxed text-slate-500 dark:text-slate-400">
                            {item.detail}
                          </p>
                          {item.remediation && (
                            <p className="mt-1.5 text-xs font-medium text-amber-600 dark:text-amber-300">
                              建议：{item.remediation}
                            </p>
                          )}
                        </div>
                        {item.id === "sunshine_service" && item.severity !== "pass" && (
                          <button
                            type="button"
                            onClick={() => void openHostEnableModal()}
                            className="shrink-0 rounded-xl bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500"
                          >
                            一键安装并开启
                          </button>
                        )}
                      </div>
                    </div>
                  ))}
                </div>

                <div className="rounded-2xl border border-slate-200/85 bg-white p-4 dark:border-slate-800 dark:bg-slate-900/70">
                  <div className="mb-2.5 flex items-center justify-between">
                    <span className="text-sm font-semibold text-slate-900 dark:text-white">
                      代理软件（Clash / Mihomo）推荐避让规则
                    </span>
                    <button
                      onClick={handleCopyRules}
                      className="inline-flex items-center gap-1.5 rounded-lg bg-slate-100 px-2.5 py-1 text-xs font-medium text-slate-700 hover:bg-slate-200 dark:bg-slate-800 dark:text-slate-200"
                    >
                      {copiedRules ? (
                        <Check className="h-3.5 w-3.5 text-emerald-500" />
                      ) : (
                        <Copy className="h-3.5 w-3.5" />
                      )}
                      {copiedRules ? "已复制" : "一键复制"}
                    </button>
                  </div>
                  <pre className="overflow-x-auto rounded-xl bg-slate-900 p-3.5 font-mono text-xs text-sky-300">
                    {report.profile.proxy.recommended_rules_snippet}
                  </pre>
                </div>

                {diffPreview && (
                  <div className="rounded-2xl border border-slate-200/85 bg-white p-4 dark:border-slate-800 dark:bg-slate-900/70">
                    <div className="mb-2 flex items-center justify-between">
                      <div>
                        <div className="text-sm font-semibold text-slate-900 dark:text-white">
                          被控端画质配置与凭据加密状态
                        </div>
                        <div className="font-mono text-[11px] text-slate-400">
                          {diffPreview.target_path} · 本地凭据：
                          {hostPairing?.sunshine_bound
                            ? hostPairing.credentials_encrypted
                              ? "已启用 Windows DPAPI 加密"
                              : "已绑定"
                            : hostPairing?.sunshine_auth_state === "uninitialized"
                              ? "待静默初始化（免注册）"
                              : "未托管"}
                        </div>
                      </div>
                      <div className="flex items-center gap-2">
                        {diffPreview.diff_lines.length > 0 && (
                          <button
                            onClick={() => void openHostEnableModal()}
                            className="rounded-lg bg-blue-600 px-2.5 py-1 text-xs font-medium text-white hover:bg-blue-500"
                          >
                            一键备份并优化
                          </button>
                        )}
                        <span className="rounded-full bg-emerald-50 px-2.5 py-0.5 text-xs font-medium text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                          {diffPreview.diff_lines.length === 0
                            ? "已达最佳基线"
                            : `${diffPreview.diff_lines.length} 项待优化`}
                        </span>
                      </div>
                    </div>
                    <pre className="max-h-36 overflow-auto rounded-xl bg-slate-900 p-3 font-mono text-xs text-emerald-300">
                      {diffPreview.diff_lines.length > 0
                        ? diffPreview.diff_lines.join("\n")
                        : "当前底层画质配置已完全符合 1:1 超清画质与无托盘静默基线。"}
                    </pre>
                  </div>
                )}

                <div className="grid grid-cols-2 gap-3 text-xs">
                  <div className="rounded-2xl border border-slate-200/85 bg-white p-4 dark:border-slate-800 dark:bg-slate-900/70">
                    <div className="mb-2 font-semibold text-slate-900 dark:text-white">
                      检测到的显卡
                    </div>
                    <div className="space-y-1.5 text-slate-600 dark:text-slate-300">
                      {report.profile.gpus
                        .filter((g) => g.vendor !== "microsoft_basic")
                        .map((g, i) => (
                          <div key={i}>
                            <div className="font-medium text-slate-800 dark:text-slate-100">
                              {g.name}（{g.dedicated_vram_mb} MB）
                            </div>
                            <div className="text-[11px] text-slate-500 dark:text-slate-400">
                              {g.capability_note}
                            </div>
                          </div>
                        ))}
                    </div>
                  </div>

                  <div className="rounded-2xl border border-slate-200/85 bg-white p-4 dark:border-slate-800 dark:bg-slate-900/70">
                    <div className="mb-2 font-semibold text-slate-900 dark:text-white">
                      物理显示器上限
                    </div>
                    <div className="space-y-1.5 text-slate-600 dark:text-slate-300">
                      {report.profile.displays.map((d, i) => (
                        <div key={i}>
                          <div className="font-medium text-slate-800 dark:text-slate-100">
                            {d.friendly_name} {d.is_primary ? "（主屏）" : ""}
                          </div>
                          <div className="text-[11px] text-slate-500 dark:text-slate-400">
                            {d.current_width}×{d.current_height} @ {d.current_refresh_hz}Hz · 最高{" "}
                            {d.max_refresh_hz}Hz
                          </div>
                        </div>
                      ))}
                    </div>
                  </div>
                </div>

                {/* Zero-Residue Host Restore / Disable Card */}
                <div className="rounded-2xl border border-slate-200/85 bg-white p-4 dark:border-slate-800 dark:bg-slate-900/70">
                  <div className="flex items-start justify-between gap-3">
                    <div>
                      <div className="flex items-center gap-1.5 text-sm font-semibold text-slate-900 dark:text-white">
                        <RotateCcw className="h-4 w-4 text-rose-500" />
                        无残留停用与系统还原
                      </div>
                      <p className="mt-0.5 text-xs text-slate-500 dark:text-slate-400">
                        清理 FineDesk 在本机写入的防火墙规则、DPAPI 托管凭据或恢复备份前的原始配置，不留系统垃圾。
                      </p>
                    </div>
                  </div>

                  <div className="mt-3 grid grid-cols-2 gap-2 text-xs text-slate-700 dark:text-slate-300">
                    <label className="flex cursor-pointer items-center gap-2 rounded-xl bg-slate-50 px-3 py-2 dark:bg-slate-800/60">
                      <input
                        type="checkbox"
                        checked={restoreClearCreds}
                        onChange={(e) => setRestoreClearCreds(e.target.checked)}
                        className="rounded border-slate-300 text-rose-600"
                      />
                      <span>清空本机 DPAPI 托管凭据</span>
                    </label>
                    <label className="flex cursor-pointer items-center gap-2 rounded-xl bg-slate-50 px-3 py-2 dark:bg-slate-800/60">
                      <input
                        type="checkbox"
                        checked={restoreRemoveFw}
                        onChange={(e) => setRestoreRemoveFw(e.target.checked)}
                        className="rounded border-slate-300 text-rose-600"
                      />
                      <span>清理 FineDesk 防火墙规则 (47995/3389)</span>
                    </label>
                    <label className="flex cursor-pointer items-center gap-2 rounded-xl bg-slate-50 px-3 py-2 dark:bg-slate-800/60">
                      <input
                        type="checkbox"
                        checked={restoreConfBak}
                        onChange={(e) => setRestoreConfBak(e.target.checked)}
                        className="rounded border-slate-300 text-rose-600"
                      />
                      <span>从最近备份还原底层画质配置</span>
                    </label>
                    <label className="flex cursor-pointer items-center gap-2 rounded-xl bg-slate-50 px-3 py-2 dark:bg-slate-800/60">
                      <input
                        type="checkbox"
                        checked={restoreStopSvc}
                        onChange={(e) => setRestoreStopSvc(e.target.checked)}
                        className="rounded border-slate-300 text-rose-600"
                      />
                      <span>同时停止后台被控引擎服务</span>
                    </label>
                  </div>

                  {restoreError && (
                    <div className="mt-2.5 rounded-xl bg-rose-50 p-2.5 text-xs text-rose-600 dark:bg-rose-500/15 dark:text-rose-300">
                      {restoreError}
                    </div>
                  )}

                  {restoreResult && (
                    <pre className="mt-2.5 max-h-28 overflow-auto rounded-xl bg-slate-900 p-2.5 font-mono text-[11px] text-emerald-300">
                      {restoreResult.logs.join("\n")}
                    </pre>
                  )}

                  <div className="mt-3 flex justify-end">
                    <button
                      disabled={restoringHost}
                      onClick={handleRestoreHost}
                      className="inline-flex items-center gap-1.5 rounded-xl border border-rose-200 bg-rose-50 px-3.5 py-1.5 text-xs font-semibold text-rose-700 transition hover:bg-rose-100 disabled:opacity-60 dark:border-rose-500/30 dark:bg-rose-500/15 dark:text-rose-300 dark:hover:bg-rose-500/25"
                    >
                      <RotateCcw className={`h-3.5 w-3.5 ${restoringHost ? "animate-spin" : ""}`} />
                      {restoringHost ? "正在执行无残留清理..." : "执行无残留清理 / 还原"}
                    </button>
                  </div>
                </div>

                <div className="rounded-2xl border border-slate-200/85 bg-white p-4 text-xs text-slate-500 dark:border-slate-800 dark:bg-slate-900/70 dark:text-slate-400">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2">
                      <span className="font-semibold text-slate-800 dark:text-slate-200">
                        关于 FineDesk 与开源许可
                      </span>
                      <span className="rounded-full bg-slate-100 px-2 py-0.5 font-mono text-[11px] font-medium text-slate-600 dark:bg-slate-800 dark:text-slate-300">
                        v{updateState?.current_version ?? "0.2.0"}
                      </span>
                    </div>
                    <div className="flex flex-wrap items-center gap-1.5">
                      <button
                        type="button"
                        disabled={checkingUpdate}
                        onClick={() => void handleManualUpdateCheck()}
                        className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-slate-50 px-2.5 py-1 text-[11px] font-medium text-slate-700 transition hover:bg-slate-100 disabled:opacity-60 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
                      >
                        <RefreshCw className={`h-3 w-3 ${checkingUpdate ? "animate-spin" : ""}`} />
                        {checkingUpdate ? "检查中..." : "检查更新"}
                      </button>
                      <button
                        type="button"
                        onClick={() => setShowWolWizard(true)}
                        className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-slate-50 px-2.5 py-1 text-[11px] font-medium text-slate-700 transition hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
                      >
                        <Power className="h-3 w-3 text-blue-500" />
                        WoL 向导
                      </button>
                      <button
                        type="button"
                        onClick={() =>
                          void openExternalUrl("https://finedesk.cc").catch((err) =>
                            showToast(String(err), true),
                          )
                        }
                        className="inline-flex items-center gap-1 rounded-lg border border-slate-200 px-2.5 py-1 text-[11px] font-medium text-slate-600 transition hover:bg-slate-50 dark:border-slate-700 dark:text-slate-300 dark:hover:bg-slate-800"
                      >
                        官网
                        <ExternalLink className="h-3 w-3" />
                      </button>
                      <button
                        type="button"
                        onClick={() =>
                          void openExternalUrl("https://github.com/FineDesk/FineDesk").catch(
                            (err) => showToast(String(err), true),
                          )
                        }
                        className="inline-flex items-center gap-1 rounded-lg border border-slate-200 px-2.5 py-1 text-[11px] font-medium text-slate-600 transition hover:bg-slate-50 dark:border-slate-700 dark:text-slate-300 dark:hover:bg-slate-800"
                      >
                        GitHub
                        <ExternalLink className="h-3 w-3" />
                      </button>
                    </div>
                  </div>
                  {updateState && updateState.stage !== "idle" && (
                    <div
                      className={`mt-2.5 flex items-center justify-between gap-2 rounded-xl px-3 py-2 text-[11px] ${
                        updateState.update_available
                          ? "bg-blue-50 text-blue-800 dark:bg-blue-500/15 dark:text-blue-200"
                          : "bg-slate-50 text-slate-600 dark:bg-slate-800/80 dark:text-slate-300"
                      }`}
                    >
                      <span>{updateState.detail}</span>
                      {updateState.update_available && (
                        <button
                          type="button"
                          onClick={() => setShowUpdateModal(true)}
                          className="shrink-0 rounded-lg bg-blue-600 px-2.5 py-1 font-semibold text-white hover:bg-blue-500"
                        >
                          查看与一键更新
                        </button>
                      )}
                    </div>
                  )}
                  <p className="mt-2 leading-relaxed">
                    FineDesk 以 GPL-3.0 协议开源，零服务器月费、零遥测上报。底层编解码与加密私网能力依托优秀开源项目：
                    Sunshine（GPL-3.0）、Moonlight（GPL-3.0）及 Tailscale（BSD-3-Clause）。
                  </p>
                </div>
              </>
            )}
          </div>
        )}

        {/* Lightweight floating toast */}
        {toastMsg && (
          <div className="pointer-events-none fixed bottom-20 left-1/2 z-40 -translate-x-1/2">
            <div
              className={`rounded-full px-4 py-2 text-xs font-medium shadow-lg ${
                toastMsg.isError
                  ? "bg-rose-600 text-white"
                  : "bg-slate-900 text-white dark:bg-slate-100 dark:text-slate-900"
              }`}
            >
              {toastMsg.text}
            </div>
          </div>
        )}
      </main>

      {/* Bottom Clean Host Status Bar (Zero-Jargon One-Click Host Control) */}
      <footer className="flex h-16 shrink-0 items-center justify-between border-t border-slate-200/80 bg-white/95 px-6 backdrop-blur-md dark:border-slate-800/80 dark:bg-slate-900/90">
        <div className="flex min-w-0 items-center gap-3">
          <span
            className={`h-2.5 w-2.5 shrink-0 rounded-full ${
              incomingSession?.active_streaming
                ? "animate-pulse bg-blue-500 shadow-[0_0_8px_rgba(59,130,246,0.55)]"
                : hostFullyReady
                  ? "bg-emerald-500 shadow-[0_0_8px_rgba(16,185,129,0.5)]"
                  : hostWarmingUp
                    ? "animate-pulse bg-sky-500"
                    : hostReady
                      ? "bg-sky-500"
                      : "bg-amber-400"
            }`}
          />
          <div className="min-w-0">
            <div className="truncate text-xs font-semibold text-slate-800 dark:text-slate-100">
              {incomingSession?.active_streaming
                ? "本机正在远程连接中"
                : hostFullyReady
                  ? "本机可被远程连接"
                  : hostWarmingUp
                    ? "正在启动本机被控引擎（约 10–20 秒自动就绪）…"
                    : hostReady && hostPairing?.sunshine_bound && hostFirewallMissing
                      ? "本机已就绪 · 内网快连端口 47995 尚未放行"
                      : hostReady
                        ? "本机已就绪 · 点击右侧启用免密快连"
                        : "本机尚未开启允许被远程控制"}
            </div>
            <div className="truncate text-[11px] text-slate-500 dark:text-slate-400">
              {report
                ? `${report.profile.tailscale.self_hostname || report.profile.hostname} · ${
                    report.profile.tailscale.self_ipv4 && primaryLanIp
                      ? `${report.profile.tailscale.self_ipv4} · 局域网 ${primaryLanIp}`
                      : report.profile.tailscale.self_ipv4
                        ? report.profile.tailscale.self_ipv4
                        : primaryLanIp
                          ? `局域网 ${primaryLanIp}`
                          : "未入网"
                  } · ${report.profile.primary_max_refresh_hz}Hz`
                : "检测中..."}
            </div>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {!hostFullyReady && !hostWarmingUp && (
            <button
              onClick={() => void openHostEnableModal()}
              className="inline-flex items-center gap-1.5 rounded-xl border border-amber-300 bg-amber-50 px-3 py-2 text-xs font-semibold text-amber-800 shadow-2xs transition hover:bg-amber-100 dark:border-amber-500/40 dark:bg-amber-500/15 dark:text-amber-200 dark:hover:bg-amber-500/25"
            >
              <ShieldAlert className="h-3.5 w-3.5" />
              {hostReady && hostPairing?.sunshine_bound && hostFirewallMissing
                ? "一键放行端口"
                : hostReady
                  ? "一键绑定授权"
                  : "一键开启被控"}
            </button>
          )}
          <button
            onClick={() => void handleOpenShareModal()}
            className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-4 py-2 text-xs font-semibold text-slate-800 shadow-2xs transition hover:border-blue-300 hover:bg-blue-50/50 hover:text-blue-700 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-100 dark:hover:border-blue-500/40 dark:hover:text-sky-300"
          >
            <Share2 className="h-3.5 w-3.5 text-blue-600 dark:text-sky-400" />
            生成专属连接码
          </button>
        </div>
      </footer>

      {/* Modal: ToDesk-Style First-Time Connect Password */}
      {passwordModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="w-full max-w-sm rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
            <div className="mb-3 flex items-center justify-between">
              <h2 className="text-base font-semibold">首次连接 {passwordModal.card.name}</h2>
              {!waitingHostApproval && (
                <button
                  onClick={() => setPasswordModal(null)}
                  className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800"
                >
                  <X className="h-4 w-4" />
                </button>
              )}
            </div>

            {passwordModal.bridgeOnline && passwordModal.bridgeSunshineBound ? (
              <>
                <p className="text-xs leading-relaxed text-slate-500 dark:text-slate-400">
                  输入对方底栏「生成专属连接码」显示的 <strong>8 位数字码</strong>（或 <strong>6 位本机密码</strong>），验证一次后以后永远一键直连。
                </p>

                <input
                  type="text"
                  autoFocus
                  disabled={waitingHostApproval}
                  value={connectPwdInput}
                  onChange={(e) => setConnectPwdInput(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !waitingHostApproval) {
                      void handleSubmitConnectPassword(false);
                    }
                  }}
                  placeholder="8 位连接码（如 4829-7316）或 6 位密码"
                  className="mt-3.5 w-full rounded-xl border border-slate-200 bg-slate-50 px-3.5 py-2.5 text-center font-mono text-base tracking-widest outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                />

                {connectModalError && (
                  <p className="mt-2 text-xs text-rose-500">{connectModalError}</p>
                )}

                <button
                  disabled={waitingHostApproval}
                  onClick={() => handleSubmitConnectPassword(false)}
                  className="mt-4 inline-flex w-full items-center justify-center gap-2 rounded-xl bg-blue-600 py-2.5 text-xs font-semibold text-white transition hover:bg-blue-500 disabled:opacity-60"
                >
                  {waitingHostApproval ? (
                    <>
                      <RefreshCw className="h-3.5 w-3.5 animate-spin" />
                      正在自动握手配对并进入桌面...
                    </>
                  ) : (
                    "验证并立即连接"
                  )}
                </button>

                <div className="mt-3 border-t border-slate-200 pt-3 text-center dark:border-slate-800">
                  <button
                    disabled={waitingHostApproval}
                    onClick={() => handleSubmitConnectPassword(true)}
                    className="text-xs font-medium text-blue-600 hover:underline disabled:opacity-50 dark:text-sky-400"
                  >
                    人就在对方电脑旁？发送请求去对方屏幕点「一键允许」
                  </button>
                </div>
              </>
            ) : (
              <>
                <p className="text-xs leading-relaxed text-slate-500 dark:text-slate-400">
                  {passwordModal.bridgeOnline
                    ? "对方电脑已打开 FineDesk，请先在对方底栏点一下「开启允许被控」即可用 6 位密码秒连。"
                    : "未检测到对方电脑开启 FineDesk 快连服务（或内网端口尚未放行）。"}
                </p>
                <p className="mt-2 text-xs text-slate-500 dark:text-slate-400">
                  你也可以直接点下方按钮获取 4 位一次性配对码：
                </p>
                {connectModalError && (
                  <p className="mt-2 text-xs text-rose-500">{connectModalError}</p>
                )}
                <button
                  disabled={waitingHostApproval}
                  onClick={() => handleSubmitConnectPassword(true)}
                  className="mt-4 w-full rounded-xl bg-blue-600 py-2.5 text-xs font-semibold text-white hover:bg-blue-500 disabled:opacity-60"
                >
                  {waitingHostApproval ? "正在获取配对码..." : "获取 4 位配对码"}
                </button>
              </>
            )}
          </div>
        </div>
      )}

      {/* Modal: One-Click Host Activation (Zero-Jargon ToDesk-Simple Onboarding) */}
      {showHostEnableModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="w-full max-w-md rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
            <div className="mb-3 flex items-center justify-between">
              <div className="flex items-center gap-2">
                <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-blue-50 text-blue-600 dark:bg-blue-500/15 dark:text-blue-400">
                  <ShieldCheck className="h-4 w-4" />
                </div>
                <div>
                  <h2 className="text-base font-semibold leading-tight">开启允许此电脑被远程控制</h2>
                  <p className="text-[11px] text-slate-500 dark:text-slate-400">
                    全自动后台部署与初始化，无需手动安装或注册额外软件
                  </p>
                </div>
              </div>
              {!enablingHost && (
                <button
                  onClick={() => setShowHostEnableModal(false)}
                  className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800"
                >
                  <X className="h-4 w-4" />
                </button>
              )}
            </div>

            {hostSetupResult?.success ? (
              <div className="mt-3 space-y-3.5">
                <div className="rounded-xl border border-emerald-200 bg-emerald-50/80 p-4 dark:border-emerald-500/30 dark:bg-emerald-500/10">
                  <div className="flex items-center gap-2 text-sm font-semibold text-emerald-800 dark:text-emerald-300">
                    <CheckCircle2 className="h-4 w-4 shrink-0" />
                    本机被控服务已全部就绪！
                  </div>
                  <p className="mt-1 text-xs text-emerald-700/90 dark:text-emerald-300/80">
                    在你的笔记本打开 FineDesk，点击此电脑并输入下方连接密码即可 1:1 超清秒连：
                  </p>
                  <div className="mt-3 flex items-center justify-between rounded-xl bg-white px-3.5 py-2.5 shadow-2xs dark:bg-slate-900">
                    <span className="font-mono text-xl font-bold tracking-[0.25em] text-slate-900 dark:text-white">
                      {hostSetupResult.pairing_status.access_password}
                    </span>
                    <button
                      onClick={handleCopyHostPwd}
                      className="inline-flex items-center gap-1 rounded-lg bg-slate-100 px-2.5 py-1 text-xs font-medium text-slate-700 hover:bg-slate-200 dark:bg-slate-800 dark:text-slate-200"
                    >
                      {copiedHostPwd ? (
                        <Check className="h-3.5 w-3.5 text-emerald-500" />
                      ) : (
                        <Copy className="h-3.5 w-3.5" />
                      )}
                      {copiedHostPwd ? "已复制" : "复制密码"}
                    </button>
                  </div>
                  <div className="mt-2 flex flex-wrap items-center gap-1.5 text-[11px] text-emerald-700/90 dark:text-emerald-300">
                    {report?.profile.tailscale.self_ipv4 && (
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopyIpText("ok-ts", report.profile.tailscale.self_ipv4!)
                        }
                        className="inline-flex items-center gap-1 rounded-lg bg-white/90 px-2 py-0.5 font-mono text-[11px] text-slate-700 shadow-2xs hover:bg-white dark:bg-slate-900 dark:text-slate-200"
                      >
                        组网 IP: {report.profile.tailscale.self_ipv4}
                        {copiedIpKey === "ok-ts" ? (
                          <Check className="h-3 w-3 text-emerald-500" />
                        ) : (
                          <Copy className="h-3 w-3 text-slate-400" />
                        )}
                      </button>
                    )}
                    {hostSetupResult.pairing_status.lan_ipv4_addresses.slice(0, 2).map((ip) => (
                      <button
                        key={ip}
                        type="button"
                        onClick={() => void handleCopyIpText(`ok-lan-${ip}`, ip)}
                        className="inline-flex items-center gap-1 rounded-lg bg-white/90 px-2 py-0.5 font-mono text-[11px] text-slate-700 shadow-2xs hover:bg-white dark:bg-slate-900 dark:text-slate-200"
                      >
                        局域网 IP: {ip}
                        {copiedIpKey === `ok-lan-${ip}` ? (
                          <Check className="h-3 w-3 text-emerald-500" />
                        ) : (
                          <Copy className="h-3 w-3 text-slate-400" />
                        )}
                      </button>
                    ))}
                  </div>
                  <div className="mt-2 flex items-center gap-1.5 text-[11px] text-emerald-700/80 dark:text-emerald-400">
                    <ShieldCheck className="h-3.5 w-3.5" />
                    全程免注册免登录、无托盘静默运行；需要让笔记本免密连接本机时，点击底栏「专属连接码」即可。
                  </div>
                </div>

                <div>
                  <button
                    onClick={() => setShowSetupLogs((v) => !v)}
                    className="text-[11px] text-slate-500 hover:text-slate-800 dark:text-slate-400 dark:hover:text-slate-200"
                  >
                    {showSetupLogs ? "收起部署日志" : `查看自动执行详情（${hostSetupResult.logs.length} 步）`}
                  </button>
                  {showSetupLogs && (
                    <pre className="mt-1.5 max-h-32 overflow-auto rounded-xl bg-slate-900 p-2.5 font-mono text-[11px] leading-relaxed text-emerald-300">
                      {hostSetupResult.logs.join("\n")}
                    </pre>
                  )}
                </div>

                <button
                  onClick={() => setShowHostEnableModal(false)}
                  className="w-full rounded-xl bg-blue-600 py-2.5 text-xs font-semibold text-white hover:bg-blue-500"
                >
                  完成
                </button>
              </div>
            ) : (
              <>
                <div className="mt-3 space-y-2.5 text-xs">
                  {/* Row 1: Ultra-HD Host Engine */}
                  <div className="rounded-xl border border-slate-200/90 bg-slate-50/70 p-3 dark:border-slate-800 dark:bg-slate-800/50">
                    <div className="flex items-center justify-between">
                      <span className="font-semibold text-slate-800 dark:text-slate-100">
                        1. 超清被控引擎（{report?.profile.primary_max_refresh_hz ? `${report.profile.primary_max_refresh_hz}Hz` : "自适应高刷"} · 4:4:4）
                      </span>
                      <span
                        className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${
                          hostOverview?.sunshine_installed && hostOverview.config_diff_count === 0
                            ? "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300"
                            : "bg-blue-50 text-blue-700 dark:bg-blue-500/15 dark:text-blue-300"
                        }`}
                      >
                        {!hostOverview?.sunshine_installed
                          ? hostOverview?.installers.sunshine_local_msi
                            ? "离线秒装"
                            : "自动安装"
                          : hostOverview.config_diff_count > 0
                            ? `将优化 ${hostOverview.config_diff_count} 项`
                            : "已就绪"}
                      </span>
                    </div>
                    <p className="mt-1 text-[11px] text-slate-500 dark:text-slate-400">
                      {!hostOverview?.sunshine_installed
                        ? `将自动静默安装内置被控引擎（${hostOverview?.installers.sunshine_size_mb ?? 32.1} MB，官方 SHA256 校验），并调好 1:1 像素对齐参数。`
                        : hostOverview.config_diff_count > 0
                          ? "已安装引擎；将自动备份原配置（.bak）并补全 1:1 像素对齐与 NVENC 编码基线。"
                          : "内置被控引擎已运行且符合 1:1 超清画质基线。"}
                    </p>
                  </div>

                  {/* Row 2: Zero-registration connection password & DPAPI */}
                  <div className="rounded-xl border border-slate-200/90 bg-slate-50/70 p-3 dark:border-slate-800 dark:bg-slate-800/50">
                    <div className="flex items-center justify-between">
                      <span className="font-semibold text-slate-800 dark:text-slate-100">
                        2. 6 位连接密码与本地加密
                      </span>
                      <span
                        className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${
                          hostOverview?.sunshine_bound
                            ? "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300"
                            : "bg-blue-50 text-blue-700 dark:bg-blue-500/15 dark:text-blue-300"
                        }`}
                      >
                        {hostOverview?.sunshine_bound ? "DPAPI 已保护" : "自动初始化"}
                      </span>
                    </div>

                    {hostOverview?.sunshine_bound ? (
                      <p className="mt-1 text-[11px] text-slate-500 dark:text-slate-400">
                        已启用免浏览器 6 位连接密码，内部凭据已受 Windows DPAPI 系统级加密保护。
                      </p>
                    ) : hostOverview?.sunshine_installed &&
                      hostOverview.sunshine_auth_state === "configured" ? (
                      <div className="mt-1.5 space-y-2">
                        <label className="flex cursor-pointer items-start gap-2 text-[11px] text-slate-700 dark:text-slate-200">
                          <input
                            type="checkbox"
                            disabled={enablingHost}
                            checked={optTakeoverExisting}
                            onChange={(e) => setOptTakeoverExisting(e.target.checked)}
                            className="mt-0.5 rounded border-slate-300 text-blue-600"
                          />
                          <span>
                            检测到本机此前已装过底层服务：<strong>由 FineDesk 一键自动接管（免记旧密码，完整保留已配对设备）</strong>
                          </span>
                        </label>
                        {!showManualLegacyBind ? (
                          <button
                            type="button"
                            onClick={() => setShowManualLegacyBind(true)}
                            className="text-[11px] text-blue-600 hover:underline dark:text-sky-400"
                          >
                            我记得原服务账号密码，想直接手动关联（不重启服务）
                          </button>
                        ) : (
                          <div className="rounded-lg border border-slate-200 bg-white p-2.5 dark:border-slate-700 dark:bg-slate-900">
                            <div className="grid grid-cols-2 gap-2">
                              <input
                                value={sunshineUser}
                                onChange={(e) => setSunshineUser(e.target.value)}
                                placeholder="原服务用户名"
                                className="rounded-lg border border-slate-200 bg-slate-50 px-2.5 py-1.5 text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
                              />
                              <input
                                type="password"
                                value={sunshinePass}
                                onChange={(e) => setSunshinePass(e.target.value)}
                                placeholder="原服务密码"
                                className="rounded-lg border border-slate-200 bg-slate-50 px-2.5 py-1.5 text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
                              />
                            </div>
                            <div className="mt-2 flex justify-end gap-2">
                              <button
                                type="button"
                                onClick={() => setShowManualLegacyBind(false)}
                                className="px-2 py-1 text-[11px] text-slate-500"
                              >
                                收起
                              </button>
                              <button
                                type="button"
                                disabled={bindingSunshine}
                                onClick={handleBindSunshine}
                                className="rounded-lg bg-slate-800 px-2.5 py-1 text-[11px] font-medium text-white hover:bg-slate-700 disabled:opacity-50"
                              >
                                {bindingSunshine ? "验证中..." : "验证关联"}
                              </button>
                            </div>
                          </div>
                        )}
                      </div>
                    ) : (
                      <p className="mt-1 text-[11px] text-slate-500 dark:text-slate-400">
                        后台自动静默生成高强度内部凭据并开启 Windows DPAPI 加密，全程零注册、零网页。
                      </p>
                    )}
                  </div>

                  {/* Row 3: Tailscale Network & Scoped Firewall */}
                  <div className="rounded-xl border border-slate-200/90 bg-slate-50/70 p-3 dark:border-slate-800 dark:bg-slate-800/50">
                    <div className="flex items-center justify-between">
                      <span className="font-semibold text-slate-800 dark:text-slate-100">
                        3. 安全内网与防火墙
                      </span>
                      <span
                        className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${
                          hostOverview?.tailscale_running && hostOverview.pairing_bridge_fw_ready
                            ? "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300"
                            : "bg-blue-50 text-blue-700 dark:bg-blue-500/15 dark:text-blue-300"
                        }`}
                      >
                        {hostOverview?.tailscale_running && hostOverview.pairing_bridge_fw_ready
                          ? "已放行"
                          : "仅限内网"}
                      </span>
                    </div>
                    <div className="mt-1.5 space-y-1.5 text-[11px] text-slate-600 dark:text-slate-300">
                      <label className="flex cursor-pointer items-center gap-2">
                        <input
                          type="checkbox"
                          disabled={enablingHost}
                          checked={optAllowLanPairing}
                          onChange={(e) => setOptAllowLanPairing(e.target.checked)}
                          className="rounded border-slate-300 text-blue-600"
                        />
                        <span>
                          允许同局域网设备免组网直连与传文件（仅限私有内网段，严禁公网）
                        </span>
                      </label>
                      <div className="text-slate-500 dark:text-slate-400">
                        {primaryLanIp
                          ? `本机局域网 IP：${localLanIps.join(" / ")} · 仅放行内网 47995，绝不暴露公网。`
                          : "将自动放行仅限内网段的 47995 端口，绝不暴露公网。"}
                      </div>
                      <label className="flex cursor-pointer items-center gap-2 pt-0.5">
                        <input
                          type="checkbox"
                          disabled={enablingHost}
                          checked={optEnableScopedRdp}
                          onChange={(e) => setOptEnableScopedRdp(e.target.checked)}
                          className="rounded border-slate-300 text-blue-600"
                        />
                        <span>同时开启应急远程桌面通道（仅限内网 100.64.0.0/10）</span>
                      </label>
                    </div>
                  </div>
                </div>

                {enablingHost && hostSetupProgress && (
                  <div className="mt-4 space-y-2">
                    <div className="flex items-center justify-between text-xs text-slate-600 dark:text-slate-300">
                      <span className="truncate pr-2">{hostSetupProgress.message}</span>
                      <span className="shrink-0 font-mono">{hostSetupProgress.percent}%</span>
                    </div>
                    <div className="h-2 w-full overflow-hidden rounded-full bg-slate-100 dark:bg-slate-800">
                      <div
                        className="h-full rounded-full bg-blue-600 transition-all duration-300"
                        style={{ width: `${hostSetupProgress.percent}%` }}
                      />
                    </div>
                  </div>
                )}

                {hostSetupError && (
                  <div className="mt-3 max-h-28 overflow-auto rounded-xl bg-rose-50 p-2.5 text-xs whitespace-pre-wrap text-rose-600 dark:bg-rose-500/15 dark:text-rose-300">
                    {hostSetupError}
                  </div>
                )}

                <div className="mt-4 flex items-center justify-end gap-2">
                  {!enablingHost && (
                    <button
                      onClick={() => setShowHostEnableModal(false)}
                      className="rounded-xl px-4 py-2 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
                    >
                      稍后再说
                    </button>
                  )}
                  <button
                    disabled={enablingHost}
                    onClick={handleOneClickEnableHost}
                    className="inline-flex flex-1 items-center justify-center gap-2 rounded-xl bg-blue-600 px-4 py-2.5 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500 disabled:opacity-60"
                  >
                    {enablingHost ? (
                      <>
                        <RefreshCw className="h-3.5 w-3.5 animate-spin" />
                        正在后台自动部署...
                      </>
                    ) : (
                      <>
                        <Sparkles className="h-3.5 w-3.5" />
                        一键开启被控（自动完成全部配置）
                      </>
                    )}
                  </button>
                </div>
              </>
            )}
          </div>
        </div>
      )}

      {/* Modal: Clean Host Connection Password Management (When Already Enabled) */}
      {showHostAuthModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="w-full max-w-md rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
            <div className="mb-3 flex items-center justify-between">
              <h2 className="text-base font-semibold">本机连接密码</h2>
              <button
                onClick={() => setShowHostAuthModal(false)}
                className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800"
              >
                <X className="h-4 w-4" />
              </button>
            </div>

            <p className="text-xs leading-relaxed text-slate-500 dark:text-slate-400">
              其他电脑首次连接本机时，输入下方密码（或在本机点一次「一键允许」）即可免浏览器自动配对并秒连桌面。
            </p>

            {/* 6-digit password box */}
            <div className="mt-3.5 rounded-xl border border-slate-200 bg-slate-50 p-3.5 dark:border-slate-800 dark:bg-slate-800/60">
              <div className="mb-2 flex items-center justify-between text-xs">
                <span className="font-medium text-slate-700 dark:text-slate-200">
                  本机连接密码（仅限内网校验）
                </span>
                <div className="flex items-center gap-1">
                  <button
                    onClick={() => setShowPwdPlain((v) => !v)}
                    title={showPwdPlain ? "隐藏密码" : "显示密码"}
                    className="rounded p-1 text-slate-500 hover:bg-slate-200 dark:hover:bg-slate-700"
                  >
                    {showPwdPlain ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
                  </button>
                  <button
                    onClick={handleCopyHostPwd}
                    title="复制密码"
                    className="rounded p-1 text-slate-500 hover:bg-slate-200 dark:hover:bg-slate-700"
                  >
                    {copiedHostPwd ? (
                      <Check className="h-3.5 w-3.5 text-emerald-500" />
                    ) : (
                      <Copy className="h-3.5 w-3.5" />
                    )}
                  </button>
                </div>
              </div>
              <div className="flex gap-2">
                <input
                  type={showPwdPlain ? "text" : "password"}
                  value={customHostPwd}
                  onChange={(e) => setCustomHostPwd(e.target.value)}
                  className="min-w-0 flex-1 rounded-xl border border-slate-200 bg-white px-3 py-1.5 font-mono text-sm tracking-wider outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-900"
                />
                <button
                  onClick={() => handleSaveHostPwd(false)}
                  className="rounded-xl bg-slate-800 px-3 py-1.5 text-xs font-medium text-white hover:bg-slate-700 dark:bg-slate-700 dark:hover:bg-slate-600"
                >
                  保存
                </button>
                <button
                  onClick={() => handleSaveHostPwd(true)}
                  className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs text-slate-600 hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-300"
                >
                  换一个
                </button>
              </div>
            </div>

            {/* 本机可连接内网地址（组网 IP + 局域网 IP 一键复制） */}
            {(report?.profile.tailscale.self_ipv4 || localLanIps.length > 0) && (
              <div className="mt-3 rounded-xl border border-slate-200/80 bg-slate-50/70 px-3 py-2.5 text-xs dark:border-slate-800 dark:bg-slate-800/40">
                <div className="mb-1.5 font-medium text-slate-600 dark:text-slate-300">
                  本机可连接内网地址（供另一台电脑添加或传文件）
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {report?.profile.tailscale.self_ipv4 && (
                    <button
                      type="button"
                      onClick={() =>
                        void handleCopyIpText("auth-ts", report.profile.tailscale.self_ipv4!)
                      }
                      className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-2.5 py-1 font-mono text-[11px] text-slate-700 hover:border-blue-300 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-200"
                    >
                      <span className="text-[10px] font-sans text-emerald-600 dark:text-emerald-400">
                        跨网
                      </span>
                      {report.profile.tailscale.self_ipv4}
                      {copiedIpKey === "auth-ts" ? (
                        <Check className="h-3 w-3 text-emerald-500" />
                      ) : (
                        <Copy className="h-3 w-3 text-slate-400" />
                      )}
                    </button>
                  )}
                  {localLanIps.slice(0, 2).map((ip) => (
                    <button
                      key={ip}
                      type="button"
                      onClick={() => void handleCopyIpText(`auth-lan-${ip}`, ip)}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-2.5 py-1 font-mono text-[11px] text-slate-700 hover:border-blue-300 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-200"
                    >
                      <span className="text-[10px] font-sans text-sky-600 dark:text-sky-400">
                        局域网
                      </span>
                      {ip}
                      {copiedIpKey === `auth-lan-${ip}` ? (
                        <Check className="h-3 w-3 text-emerald-500" />
                      ) : (
                        <Copy className="h-3 w-3 text-slate-400" />
                      )}
                    </button>
                  ))}
                </div>
              </div>
            )}

            {/* Pure LAN Direct Toggle */}
            <label className="mt-3 flex cursor-pointer items-center justify-between gap-2 rounded-xl border border-slate-200/80 bg-slate-50/70 px-3.5 py-2.5 text-xs dark:border-slate-800 dark:bg-slate-800/40">
              <div>
                <div className="font-medium text-slate-800 dark:text-slate-100">
                  允许同局域网设备免组网直连与传文件
                </div>
                <div className="text-[11px] text-slate-500 dark:text-slate-400">
                  仅限私有内网段（192.168 / 10 / 172.16），公网始终拦截
                </div>
              </div>
              <input
                type="checkbox"
                checked={hostPairing?.allow_lan_pairing ?? true}
                onChange={(e) => void handleToggleLanPairing(e.target.checked)}
                className="h-4 w-4 rounded border-slate-300 text-blue-600"
              />
            </label>

            {/* Security & Firewall Status Summary */}
            <div className="mt-3 flex items-center justify-between rounded-xl border border-emerald-200/80 bg-emerald-50/60 px-3.5 py-2.5 text-xs dark:border-emerald-500/25 dark:bg-emerald-500/10">
              <div className="flex items-center gap-2 text-emerald-800 dark:text-emerald-300">
                <ShieldCheck className="h-4 w-4 shrink-0" />
                <span>
                  {hostPairing?.credentials_encrypted
                    ? "已启用 Windows DPAPI 本地加密"
                    : "本机托管服务已激活"}
                </span>
              </div>
              {hostPairing?.firewall_scope === "tailscale_and_lan" ? (
                <span className="rounded-full bg-emerald-100 px-2 py-0.5 text-[10px] font-medium text-emerald-700 dark:bg-emerald-500/20 dark:text-emerald-300">
                  已放行组网+局域网
                </span>
              ) : hostPairing?.firewall_scope === "tailscale_only" &&
                hostPairing.allow_lan_pairing ? (
                <button
                  onClick={() => void handleAllowFirewall(true)}
                  className="inline-flex items-center gap-1 rounded-lg bg-amber-600 px-2 py-0.5 text-[11px] font-medium text-white hover:bg-amber-500"
                >
                  <Shield className="h-3 w-3" />
                  放行局域网端口
                </button>
              ) : hostPairing?.firewall_rule_present ? (
                <span className="rounded-full bg-emerald-100 px-2 py-0.5 text-[10px] font-medium text-emerald-700 dark:bg-emerald-500/20 dark:text-emerald-300">
                  仅限组网放行
                </span>
              ) : (
                <button
                  onClick={() => void handleAllowFirewall()}
                  className="inline-flex items-center gap-1 rounded-lg bg-amber-600 px-2 py-0.5 text-[11px] font-medium text-white hover:bg-amber-500"
                >
                  <Shield className="h-3 w-3" />
                  放行内网端口
                </button>
              )}
            </div>

            {hostAuthError && (
              <div className="mt-2.5 rounded-xl bg-rose-50 p-2.5 text-xs text-rose-600 dark:bg-rose-500/15 dark:text-rose-300">
                {hostAuthError}
              </div>
            )}

            <div className="mt-3.5 flex items-center justify-between border-t border-slate-200/80 pt-3 text-[11px] dark:border-slate-800">
              <div className="flex items-center gap-3">
                <button
                  onClick={() => {
                    setShowHostAuthModal(false);
                    void openHostEnableModal();
                  }}
                  className="text-slate-500 hover:text-blue-600 dark:text-slate-400 dark:hover:text-sky-400"
                >
                  重新部署服务
                </button>
                <button
                  onClick={() => void handleOpenReceivedDir()}
                  title={hostPairing?.received_files_dir || "D:\\FineDesk-Received"}
                  className="inline-flex items-center gap-1 text-slate-500 hover:text-blue-600 dark:text-slate-400 dark:hover:text-sky-400"
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  打开文件接收目录
                </button>
              </div>
              <button
                onClick={() => setShowHostAuthModal(false)}
                className="rounded-lg bg-slate-100 px-3 py-1 font-medium text-slate-700 hover:bg-slate-200 dark:bg-slate-800 dark:text-slate-200"
              >
                完成
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Modal: Moonlight Fallback Setup (Diagnostics / offline recovery) */}
      {showRuntimeModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="w-full max-w-md rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
            <div className="mb-3 flex items-center justify-between">
              <h2 className="text-base font-semibold">管理超清解码引擎</h2>
              {!installingRuntime && (
                <button
                  onClick={() => setShowRuntimeModal(false)}
                  className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800"
                >
                  <X className="h-4 w-4" />
                </button>
              )}
            </div>
            <p className="text-xs leading-relaxed text-slate-500 dark:text-slate-400">
              正常情况下 FineDesk 会静默自动准备内置超清画面引擎；若离线环境需要手动覆盖，可在此导入官方离线包。
            </p>

            {runtimeStatus?.detected_local_archive && !installingRuntime && (
              <div className="mt-3.5 rounded-xl border border-emerald-200 bg-emerald-50/80 p-3 dark:border-emerald-500/30 dark:bg-emerald-500/10">
                <div className="text-xs font-medium text-emerald-800 dark:text-emerald-300">
                  检测到本地官方压缩包
                </div>
                <div className="mt-0.5 truncate font-mono text-[11px] text-emerald-700/80 dark:text-emerald-400/80">
                  {runtimeStatus.detected_local_archive}
                </div>
                <button
                  onClick={() =>
                    handleInstallFromLocal(runtimeStatus.detected_local_archive ?? "")
                  }
                  className="mt-2.5 inline-flex w-full items-center justify-center gap-1.5 rounded-xl bg-emerald-600 px-3 py-2 text-xs font-semibold text-white hover:bg-emerald-500"
                >
                  <FolderArchive className="h-3.5 w-3.5" />
                  立即校验并离线安装
                </button>
              </div>
            )}

            {!installingRuntime ? (
              <div className="mt-3.5 space-y-3">
                <button
                  onClick={handleInstallOnline}
                  className="inline-flex w-full items-center justify-center gap-2 rounded-xl bg-blue-600 px-4 py-2.5 text-xs font-semibold text-white hover:bg-blue-500"
                >
                  <CloudDownload className="h-4 w-4" />
                  从官方源下载并校验安装
                </button>

                <div className="border-t border-slate-200 pt-3 dark:border-slate-800">
                  <div className="flex gap-2">
                    <input
                      value={localZipInput}
                      onChange={(e) => setLocalZipInput(e.target.value)}
                      placeholder="输入本地离线画面引擎压缩包路径（.zip）"
                      className="min-w-0 flex-1 rounded-xl border border-slate-200 bg-slate-50 px-3 py-1.5 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
                    />
                    <button
                      onClick={() => handleInstallFromLocal()}
                      className="shrink-0 rounded-xl border border-slate-200 px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 dark:border-slate-700 dark:text-slate-200 dark:hover:bg-slate-800"
                    >
                      离线导入
                    </button>
                  </div>
                </div>
              </div>
            ) : (
              <div className="mt-4 space-y-2">
                <div className="flex items-center justify-between text-xs text-slate-600 dark:text-slate-300">
                  <span>
                    {downloadProgress?.stage === "verifying"
                      ? "正在校验 SHA256 完整性..."
                      : downloadProgress?.stage === "extracting"
                        ? "正在解压并配置便携模式..."
                        : "正在下载官方组件..."}
                  </span>
                  <span className="font-mono">{progressPercent}%</span>
                </div>
                <div className="h-2 w-full overflow-hidden rounded-full bg-slate-100 dark:bg-slate-800">
                  <div
                    className="h-full rounded-full bg-blue-600 transition-all duration-300"
                    style={{ width: `${progressPercent}%` }}
                  />
                </div>
              </div>
            )}

            {runtimeError && (
              <div className="mt-3 rounded-xl bg-rose-50 p-3 text-xs text-rose-700 dark:bg-rose-500/15 dark:text-rose-300">
                {runtimeError}
              </div>
            )}
          </div>
        </div>
      )}

      {/* Modal: Manual 4-digit PIN Fallback */}
      {pairInfo && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="w-full max-w-sm rounded-2xl border border-slate-200 bg-white p-5 text-center shadow-xl dark:border-slate-800 dark:bg-slate-900">
            <h2 className="text-base font-semibold">正在配对 {pairInfo.host}</h2>
            <p className="mt-1.5 text-xs leading-relaxed text-slate-500 dark:text-slate-400">
              {pairInfo.note ?? "请在被控电脑的管理界面输入下方 4 位配对码，完成后会自动进入桌面："}
            </p>
            <div className="my-4 rounded-2xl bg-slate-100 py-4 font-mono text-3xl font-bold tracking-[0.35em] text-blue-600 dark:bg-slate-800 dark:text-sky-400">
              {pairInfo.pin}
            </div>
            <button
              onClick={() => setPairInfo(null)}
              className="w-full rounded-xl bg-blue-600 py-2 text-xs font-semibold text-white hover:bg-blue-500"
            >
              关闭提示
            </button>
          </div>
        </div>
      )}

      {/* Modal: Add / Edit Device */}
      {showAddModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="w-full max-w-md rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
            <div className="mb-4 flex items-center justify-between">
              <h2 className="text-base font-semibold">
                {editingCard ? "修改设备信息" : "添加远程电脑"}
              </h2>
              <button
                onClick={() => setShowAddModal(false)}
                className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <div className="space-y-3 text-xs">
              <div>
                <label className="mb-1 block font-medium text-slate-600 dark:text-slate-300">
                  电脑名称
                </label>
                <input
                  value={newName}
                  onChange={(e) => setNewName(e.target.value)}
                  placeholder="例如：办公室台式机"
                  className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 text-sm outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                />
              </div>
              <div>
                <label className="mb-1 block font-medium text-slate-600 dark:text-slate-300">
                  电脑 IP 地址（支持局域网 IP 或跨网加密 IP）
                </label>
                <input
                  value={newIp}
                  onChange={(e) => setNewIp(e.target.value)}
                  placeholder="例如：192.168.1.100 或 100.64.0.10"
                  className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 font-mono text-sm outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                />
              </div>
              <div>
                <label className="mb-1 block font-medium text-slate-600 dark:text-slate-300">
                  对方显示器最高刷新率（Hz，默认 120）
                </label>
                <input
                  value={newMaxHz}
                  onChange={(e) => setNewMaxHz(e.target.value)}
                  type="number"
                  className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 font-mono text-sm outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                />
              </div>
              <div>
                <label className="mb-1.5 block font-medium text-slate-600 dark:text-slate-300">
                  默认显示模式（连接后也可在顶边条随时切换）
                </label>
                <div className="grid grid-cols-2 gap-2">
                  <button
                    type="button"
                    onClick={() => setNewPreferWindowed(false)}
                    className={`inline-flex items-center justify-center gap-1.5 rounded-xl border px-3 py-2 text-xs font-medium transition ${
                      !newPreferWindowed
                        ? "border-blue-500 bg-blue-50 text-blue-700 dark:border-blue-500/60 dark:bg-blue-500/15 dark:text-sky-300"
                        : "border-slate-200 bg-slate-50 text-slate-600 hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300"
                    }`}
                  >
                    <Maximize2 className="h-3.5 w-3.5" />
                    1:1 全屏（推荐）
                  </button>
                  <button
                    type="button"
                    onClick={() => setNewPreferWindowed(true)}
                    className={`inline-flex items-center justify-center gap-1.5 rounded-xl border px-3 py-2 text-xs font-medium transition ${
                      newPreferWindowed
                        ? "border-blue-500 bg-blue-50 text-blue-700 dark:border-blue-500/60 dark:bg-blue-500/15 dark:text-sky-300"
                        : "border-slate-200 bg-slate-50 text-slate-600 hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300"
                    }`}
                  >
                    <AppWindow className="h-3.5 w-3.5" />
                    窗口模式（可缩放）
                  </button>
                </div>
              </div>
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                <div>
                  <label className="mb-1 block font-medium text-slate-600 dark:text-slate-300">
                    网卡 MAC（可选 · 远程开机）
                  </label>
                  <input
                    value={newMacAddress}
                    onChange={(e) => setNewMacAddress(e.target.value)}
                    placeholder="AA:BB:CC:DD:EE:FF"
                    className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 font-mono text-xs outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                  />
                </div>
                <div>
                  <label className="mb-1 block font-medium text-slate-600 dark:text-slate-300">
                    子网掩码 / 前缀（可选）
                  </label>
                  <input
                    value={newSubnetMask}
                    onChange={(e) => setNewSubnetMask(e.target.value)}
                    placeholder="255.255.255.0 或 24"
                    className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 font-mono text-xs outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                  />
                </div>
              </div>
              <div>
                <label className="mb-1 block font-medium text-slate-600 dark:text-slate-300">
                  定向广播 IP（可选，留空按子网自动计算）
                </label>
                <input
                  value={newWolBroadcastIp}
                  onChange={(e) => setNewWolBroadcastIp(e.target.value)}
                  placeholder="例如：192.168.1.255"
                  className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 font-mono text-xs outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                />
              </div>
              <label className="flex cursor-pointer items-center gap-2 rounded-xl border border-slate-200/80 bg-slate-50/70 px-3 py-2 text-[11px] text-slate-600 dark:border-slate-800 dark:bg-slate-800/60 dark:text-slate-300">
                <input
                  type="checkbox"
                  checked={newWolRelayEnabled}
                  onChange={(e) => setNewWolRelayEnabled(e.target.checked)}
                  className="rounded border-slate-300 text-blue-600"
                />
                <span>离线时允许通过跨网盲信箱代唤醒</span>
              </label>
            </div>
            <div className="mt-5 flex justify-end gap-2">
              <button
                onClick={() => setShowAddModal(false)}
                className="rounded-xl px-4 py-2 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
              >
                取消
              </button>
              <button
                onClick={handleSaveDeviceForm}
                className="rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-500"
              >
                保存电脑
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Modal: Unified Add Computer (Auto-routes 8-Digit Permanent/Temp Code + Offline Codes + Manual IP) */}
      {showUnifiedAddModal && (
        <UnifiedAddComputerModal
          initialTab={unifiedAddInitialTab}
          relaySettings={relaySettings}
          setupProgress={hostSetupProgress}
          onRelayUpdated={(next) => {
            setRelaySettings(next);
            setRelayUrlDraft(next.relay_url);
            setRelayTtlDraft(next.ttl_secs || 300);
          }}
          onShareImported={async (msg) => {
            await refreshAll();
            showToast(msg);
          }}
          onTempConnected={async (msg) => {
            await refreshAll();
            showToast(msg);
          }}
          onManualSaved={async (card) => {
            const next = [
              ...savedCards.filter((c) => c.tailscale_ip !== card.tailscale_ip),
              card,
            ];
            setSavedCards(next);
            await saveDevices(next);
            void pingDeviceLatency(card.tailscale_ip)
              .then((res) => setPingMap((prev) => ({ ...prev, [card.tailscale_ip]: res })))
              .catch(() => {});
            showToast(`已保存电脑「${card.name}」`);
          }}
          onShowToast={showToast}
          onClose={() => setShowUnifiedAddModal(false)}
        />
      )}

      {/* Modal: Push Update & One-Click SHA-256 Installer (R2) */}
      {showUpdateModal && updateState && (
        <UpdateModal
          state={updateState}
          busy={updateBusy}
          stagingPath={updateStagingPath}
          onCheckAgain={async () => {
            setUpdateBusy(true);
            try {
              const snap = await checkAppUpdateV2(true);
              setUpdateState(snap);
            } catch (err) {
              showToast(String(err), true);
            } finally {
              setUpdateBusy(false);
            }
          }}
          onDownloadAndInstall={async () => {
            setUpdateBusy(true);
            try {
              const out = await downloadAndInstallUpdate();
              if (out.staging_path) {
                setUpdateStagingPath(out.staging_path);
              }
              showToast(out.message);
            } catch (err) {
              showToast(String(err), true);
            } finally {
              setUpdateBusy(false);
            }
          }}
          onInstallReady={async () => {
            setUpdateBusy(true);
            try {
              const out = await installReadyUpdate();
              if (out.staging_path) {
                setUpdateStagingPath(out.staging_path);
              }
              showToast(out.message);
            } catch (err) {
              showToast(String(err), true);
            } finally {
              setUpdateBusy(false);
            }
          }}
          onDismissPush={async (version) => {
            try {
              const snap = await dismissUpdatePush(version ?? null);
              setUpdateState(snap);
            } catch {
              // ignore
            }
            setShowUpdateModal(false);
          }}
          onOpenReleasePage={async (url) => {
            await openExternalUrl(url).catch((err) => showToast(String(err), true));
          }}
          onRevealStaging={async (path) => {
            await revealFileInExplorer(path).catch((err) => showToast(String(err), true));
          }}
          onClose={() => setShowUpdateModal(false)}
        />
      )}

      {/* Modal: BIOS/NIC WoL Wizard & Cross-Network Relay Channels (R3) */}
      {showWolWizard && (
        <WolWizardModal
          onShowToast={showToast}
          onClose={() => {
            setShowWolWizard(false);
            void syncDaemonServiceConfig().catch(() => {});
          }}
        />
      )}

      {/* Modal: Fast P2P File & Folder Batch Transfer Over Port 47995 */}
      {fileModalCard && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="relative w-full max-w-lg rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
            {dragOverWindow && !sendingFile && (
              <div className="pointer-events-none absolute inset-2 z-20 flex flex-col items-center justify-center rounded-2xl border-2 border-dashed border-blue-500 bg-blue-50/92 text-center backdrop-blur-xs dark:bg-slate-900/92">
                <FolderUp className="mb-2 h-8 w-8 text-blue-600" />
                <div className="text-sm font-semibold text-blue-800 dark:text-sky-300">
                  松开添加到待发送队列
                </div>
                <div className="mt-0.5 text-xs text-blue-600/80 dark:text-slate-400">
                  支持一次拖入多个文件及整个文件夹
                </div>
              </div>
            )}

            <div className="mb-3 flex items-center justify-between">
              <div className="flex items-center gap-2">
                <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-blue-50 text-blue-600 dark:bg-blue-500/15 dark:text-blue-400">
                  <FileUp className="h-4 w-4" />
                </div>
                <div>
                  <h2 className="text-base font-semibold leading-tight">
                    极速传文件 / 文件夹给 {fileModalCard.name}
                  </h2>
                  <p className="font-mono text-[11px] text-slate-500 dark:text-slate-400">
                    {fileModalCard.tailscale_ip}:47995 · 多文件队列 · 整目录原样还原 · SHA256 校验
                  </p>
                </div>
              </div>
              {!sendingFile && (
                <button
                  onClick={() => setFileModalCard(null)}
                  className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800"
                >
                  <X className="h-4 w-4" />
                </button>
              )}
            </div>

            {fileBatchResults.length > 0 && !sendingFile ? (
              <div className="mt-3 space-y-3">
                <div className="max-h-56 space-y-2 overflow-y-auto rounded-xl border border-emerald-200 bg-emerald-50/85 p-3.5 text-xs dark:border-emerald-500/30 dark:bg-emerald-500/10">
                  <div className="flex items-center gap-1.5 font-semibold text-emerald-800 dark:text-emerald-300">
                    <CheckCircle2 className="h-4 w-4 shrink-0" />
                    已成功极速送达 {fileBatchResults.length} 项（SHA256 完整校验通过）！
                  </div>
                  {fileBatchResults.map((res, idx) => (
                    <div
                      key={`${res.saved_path ?? idx}-${idx}`}
                      className="rounded-lg bg-white/80 px-2.5 py-2 text-[11px] dark:bg-slate-900/60"
                    >
                      <div className="flex items-center justify-between gap-2 font-medium text-emerald-900 dark:text-emerald-200">
                        <span className="inline-flex min-w-0 items-center gap-1.5 truncate">
                          {res.is_folder ? (
                            <Folder className="h-3.5 w-3.5 shrink-0 text-amber-500" />
                          ) : (
                            <FileCheck2 className="h-3.5 w-3.5 shrink-0 text-emerald-500" />
                          )}
                          <span className="truncate">{res.file_name}</span>
                        </span>
                        <span className="shrink-0 font-mono text-emerald-700/80 dark:text-emerald-300/80">
                          {res.is_folder ? `共 ${res.item_count ?? 0} 个文件 · ` : ""}
                          {formatBytes(res.size_bytes)}
                        </span>
                      </div>
                      {res.saved_path && (
                        <div className="mt-0.5 truncate font-mono text-[10px] text-slate-500 dark:text-slate-400">
                          对方保存：{res.saved_path}
                        </div>
                      )}
                    </div>
                  ))}
                </div>
                <div className="flex justify-end gap-2">
                  <button
                    onClick={() => {
                      setFileBatchResults([]);
                      setQueuedFiles([]);
                      setFilePathInput("");
                      setFileProgress(null);
                    }}
                    className="rounded-xl border border-slate-200 px-3.5 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 dark:border-slate-700 dark:text-slate-200 dark:hover:bg-slate-800"
                  >
                    继续发送更多
                  </button>
                  <button
                    onClick={() => setFileModalCard(null)}
                    className="rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-500"
                  >
                    完成
                  </button>
                </div>
              </div>
            ) : (
              <div className="mt-3 space-y-3 text-xs">
                <div>
                  <label className="mb-1.5 block font-medium text-slate-600 dark:text-slate-300">
                    1. 选择要发送的文件或文件夹（支持多选、整文件夹及直接拖入本窗口，不限文件大小，流式直传）
                  </label>
                  <div className="flex flex-wrap gap-2">
                    <button
                      type="button"
                      disabled={sendingFile}
                      onClick={() => void handlePickLocalFiles()}
                      className="inline-flex shrink-0 items-center gap-1.5 rounded-xl bg-slate-900 px-3 py-2 text-xs font-medium text-white hover:bg-slate-800 disabled:opacity-60 dark:bg-slate-700 dark:hover:bg-slate-600"
                    >
                      <FileUp className="h-3.5 w-3.5" />
                      选择文件（可多选）
                    </button>
                    <button
                      type="button"
                      disabled={sendingFile}
                      onClick={() => void handlePickLocalFolder()}
                      className="inline-flex shrink-0 items-center gap-1.5 rounded-xl border border-amber-200 bg-amber-50 px-3 py-2 text-xs font-medium text-amber-800 hover:bg-amber-100 disabled:opacity-60 dark:border-amber-500/35 dark:bg-amber-500/15 dark:text-amber-200 dark:hover:bg-amber-500/25"
                    >
                      <FolderUp className="h-3.5 w-3.5" />
                      选择文件夹
                    </button>
                    <div className="flex min-w-[200px] flex-1 gap-1.5">
                      <input
                        disabled={sendingFile}
                        value={filePathInput}
                        onChange={(e) => setFilePathInput(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" && !sendingFile) {
                            void handleAddManualPath();
                          }
                        }}
                        placeholder="或粘贴文件/文件夹路径后回车加入"
                        className="min-w-0 flex-1 rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 font-mono text-xs outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                      />
                      {filePathInput.trim() && (
                        <button
                          type="button"
                          disabled={sendingFile}
                          onClick={() => void handleAddManualPath()}
                          className="shrink-0 rounded-xl border border-slate-200 px-2.5 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:border-slate-700 dark:text-slate-300"
                        >
                          加入
                        </button>
                      )}
                    </div>
                  </div>

                  {queuedFiles.length > 0 && (
                    <div className="mt-2 max-h-36 space-y-1.5 overflow-y-auto rounded-xl border border-slate-200/80 bg-slate-50/75 p-2 dark:border-slate-800 dark:bg-slate-800/50">
                      <div className="flex items-center justify-between px-1 text-[11px] text-slate-500 dark:text-slate-400">
                        <span>待发送队列（共 {queuedFiles.length} 项）</span>
                        {!sendingFile && (
                          <button
                            type="button"
                            onClick={() => setQueuedFiles([])}
                            className="text-rose-500 hover:underline"
                          >
                            清空队列
                          </button>
                        )}
                      </div>
                      {queuedFiles.map((item) => (
                        <div
                          key={item.path}
                          className="flex items-center justify-between gap-2 rounded-lg bg-white px-2.5 py-1.5 text-[11px] shadow-2xs dark:bg-slate-900"
                        >
                          <div className="flex min-w-0 items-center gap-1.5">
                            {item.is_folder ? (
                              <Folder className="h-3.5 w-3.5 shrink-0 text-amber-500" />
                            ) : (
                              <FileCheck2 className="h-3.5 w-3.5 shrink-0 text-blue-500" />
                            )}
                            <span className="truncate font-medium text-slate-800 dark:text-slate-100">
                              {item.file_name}
                            </span>
                          </div>
                          <div className="flex shrink-0 items-center gap-2">
                            <span className="font-mono text-slate-500 dark:text-slate-400">
                              {item.is_folder ? `${item.item_count} 个文件 · ` : ""}
                              {formatBytes(item.size_bytes)}
                            </span>
                            {!sendingFile && (
                              <button
                                type="button"
                                onClick={() =>
                                  setQueuedFiles((prev) => prev.filter((x) => x.path !== item.path))
                                }
                                className="rounded p-0.5 text-slate-400 hover:bg-slate-100 hover:text-rose-500 dark:hover:bg-slate-800"
                              >
                                <X className="h-3 w-3" />
                              </button>
                            )}
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                </div>

                <div>
                  {hasSavedPeerPwd(fileModalCard.tailscale_ip) && !overrideFilePwd ? (
                    <div className="flex items-center justify-between rounded-xl border border-emerald-200/90 bg-emerald-50/75 px-3 py-2.5 text-xs dark:border-emerald-500/30 dark:bg-emerald-500/10">
                      <div className="flex items-center gap-2 text-emerald-800 dark:text-emerald-300">
                        <ShieldCheck className="h-4 w-4 shrink-0" />
                        <span>已自动沿用该设备连接密码（免重复输入 · DPAPI 加密）</span>
                      </div>
                      <button
                        type="button"
                        disabled={sendingFile}
                        onClick={() => setOverrideFilePwd(true)}
                        className="shrink-0 text-[11px] font-medium text-emerald-700 hover:underline dark:text-emerald-300"
                      >
                        更换密码
                      </button>
                    </div>
                  ) : (
                    <>
                      <div className="mb-1 flex items-center justify-between">
                        <label className="font-medium text-slate-600 dark:text-slate-300">
                          2. 对方 FineDesk 底部显示的 6 位连接密码
                        </label>
                        {hasSavedPeerPwd(fileModalCard.tailscale_ip) && (
                          <button
                            type="button"
                            disabled={sendingFile}
                            onClick={() => {
                              setOverrideFilePwd(false);
                              setFilePwdInput("");
                              setFileError(null);
                            }}
                            className="text-[11px] font-medium text-blue-600 hover:underline dark:text-sky-400"
                          >
                            使用已记住密码
                          </button>
                        )}
                      </div>
                      <input
                        type="password"
                        disabled={sendingFile}
                        value={filePwdInput}
                        onChange={(e) => setFilePwdInput(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" && !sendingFile) {
                            void handleSendFile();
                          }
                        }}
                        placeholder="仅需验证一次，成功后自动通过 DPAPI 本地加密永久免密"
                        className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 font-mono text-sm tracking-widest outline-none placeholder:font-sans placeholder:text-xs placeholder:tracking-normal focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                      />
                    </>
                  )}
                </div>

                {sendingFile && fileProgress && (
                  <div className="space-y-1.5 rounded-xl bg-slate-50 p-3 dark:bg-slate-800/60">
                    <div className="flex items-center justify-between text-[11px] text-slate-600 dark:text-slate-300">
                      <span className="truncate pr-2">
                        {fileBatchIndex && fileBatchIndex.total > 1
                          ? `第 ${fileBatchIndex.current}/${fileBatchIndex.total} 项 · `
                          : ""}
                        {fileProgress.stage === "packing"
                          ? fileProgress.sent_bytes > 0
                            ? `正在零压缩打包「${fileProgress.file_name}」· 已打包 ${formatBytes(fileProgress.sent_bytes)}（${fileProgress.speed_mbps.toFixed(1)} MB/s）`
                            : `正在零压缩打包文件夹「${fileProgress.file_name}」...`
                          : fileProgress.stage === "hashing"
                            ? fileProgress.speed_mbps > 0
                              ? `正在校验「${fileProgress.file_name}」SHA256 · ${fileProgress.speed_mbps.toFixed(1)} MB/s`
                              : `正在计算「${fileProgress.file_name}」SHA256 校验码...`
                            : fileProgress.stage === "verifying"
                              ? "传输完成，等待对方校验并原样还原..."
                              : `极速传输「${fileProgress.file_name}」· ${fileProgress.speed_mbps.toFixed(1)} MB/s`}
                      </span>
                      <span className="shrink-0 font-mono">
                        {fileProgress.total_bytes > 0
                          ? `${Math.min(100, Math.round((fileProgress.sent_bytes / fileProgress.total_bytes) * 100))}%`
                          : "..."}
                      </span>
                    </div>
                    <div className="h-2 w-full overflow-hidden rounded-full bg-slate-200 dark:bg-slate-700">
                      <div
                        className="h-full rounded-full bg-blue-600 transition-all duration-150"
                        style={{
                          width: `${
                            fileProgress.total_bytes > 0
                              ? Math.min(
                                  100,
                                  Math.round(
                                    (fileProgress.sent_bytes / fileProgress.total_bytes) * 100,
                                  ),
                                )
                              : 15
                          }%`,
                        }}
                      />
                    </div>
                    {fileProgress.total_bytes > 0 && (
                      <div className="text-right font-mono text-[10px] text-slate-400">
                        {formatBytes(fileProgress.sent_bytes)} /{" "}
                        {formatBytes(fileProgress.total_bytes)}
                      </div>
                    )}
                  </div>
                )}

                {fileError && (
                  <div className="rounded-xl bg-rose-50 p-2.5 text-xs text-rose-600 dark:bg-rose-500/15 dark:text-rose-300">
                    {fileError}
                  </div>
                )}

                <div className="flex justify-end gap-2 pt-1">
                  {!sendingFile && (
                    <button
                      onClick={() => setFileModalCard(null)}
                      className="rounded-xl px-4 py-2 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
                    >
                      取消
                    </button>
                  )}
                  <button
                    disabled={sendingFile}
                    onClick={handleSendFile}
                    className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white shadow-2xs hover:bg-blue-500 disabled:opacity-60"
                  >
                    {sendingFile ? (
                      <>
                        <RefreshCw className="h-3.5 w-3.5 animate-spin" />
                        正在极速发送...
                      </>
                    ) : (
                      <>
                        <Send className="h-3.5 w-3.5" />
                        {queuedFiles.length > 1
                          ? `立即发送全部 ${queuedFiles.length} 项`
                          : "立即发送"}
                      </>
                    )}
                  </button>
                </div>
              </div>
            )}
          </div>
        </div>
      )}

      {/* Modal: Host Exclusive Share Code (P0 8-Digit Short Code + P1 Lock-Free Clipboard Auto-Capture) */}
      {showShareModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="w-full max-w-lg rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
            <div className="mb-3 flex items-center justify-between">
              <h2 className="text-base font-semibold">生成本机专属连接码</h2>
              <button
                disabled={autoJoiningHostWan}
                onClick={() => setShowShareModal(false)}
                className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 disabled:opacity-40 dark:hover:bg-slate-800"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            {!hostFullyReady && (
              <div className="mb-3 flex items-center justify-between gap-3 rounded-xl border border-amber-200/90 bg-amber-50/85 px-3.5 py-2.5 text-xs text-amber-800 dark:border-amber-500/30 dark:bg-amber-500/10 dark:text-amber-200">
                <span>本机尚未完成被控授权准备，需先一键开启后其他电脑才可免密直连。</span>
                <button
                  type="button"
                  onClick={() => {
                    setShowShareModal(false);
                    void openHostEnableModal();
                  }}
                  className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-blue-600 px-3 py-1.5 text-[11px] font-semibold text-white hover:bg-blue-500"
                >
                  <Sparkles className="h-3 w-3" />
                  一键开启允许被控
                </button>
              </div>
            )}
            <p className="mb-3 text-xs leading-relaxed text-slate-500 dark:text-slate-400">
              已自动打包<strong>本机地址 + {report?.profile.primary_max_refresh_hz ? `${report.profile.primary_max_refresh_hz}Hz` : "原生高刷"} 超清参数 + 6 位连接密码</strong>。新电脑点「添加电脑」输入 8 位数字即可免账号一键直连。
            </p>

            {/* P1: Cross-Internet AuthKey Auto-Capture + Auto Host Silent Join */}
            {shareAuthKey.trim() && !editingShareKey ? (
              <div className="mb-3 rounded-xl border border-emerald-200/90 bg-emerald-50/70 px-3 py-2 text-xs text-emerald-800 dark:border-emerald-500/30 dark:bg-emerald-500/10 dark:text-emerald-200">
                <div className="flex items-center justify-between gap-2">
                  <span>
                    {capturedKeyBanner ??
                      "✓ 已加密记住跨外网密钥（新电脑输码即自动入网，全程免登录）"}
                  </span>
                  <button
                    type="button"
                    disabled={autoJoiningHostWan}
                    onClick={() => {
                      setCapturedKeyBanner(null);
                      setEditingShareKey(true);
                    }}
                    className="ml-2 shrink-0 text-[11px] font-medium text-blue-600 hover:underline dark:text-sky-400"
                  >
                    更换密钥
                  </button>
                </div>
                {autoJoiningHostWan && hostSetupProgress && (
                  <div className="mt-2 space-y-1">
                    <div className="flex justify-between text-[11px] text-blue-700 dark:text-sky-300">
                      <span>{hostSetupProgress.message}</span>
                      <span>{hostSetupProgress.percent}%</span>
                    </div>
                    <div className="h-1.5 w-full overflow-hidden rounded-full bg-emerald-200/70 dark:bg-slate-700">
                      <div
                        className="h-full rounded-full bg-blue-600 transition-all"
                        style={{ width: `${hostSetupProgress.percent}%` }}
                      />
                    </div>
                  </div>
                )}
              </div>
            ) : (
              <div className="mb-3 rounded-xl border border-slate-200/90 bg-slate-50/70 p-3 dark:border-slate-800 dark:bg-slate-800/40">
                <div className="mb-1.5 flex items-center justify-between gap-2">
                  <label className="text-xs font-medium text-slate-700 dark:text-slate-200">
                    跨外网免登录密钥（仅跨外网需绑一次，复制即自动捕获）
                  </label>
                  <div className="flex shrink-0 items-center gap-2">
                    <button
                      type="button"
                      onClick={() => {
                        void startAuthKeyClipboardWatch().catch(() => {});
                        setWatchingClipboard(true);
                        void openExternalUrl("https://login.tailscale.com/admin/settings/keys");
                      }}
                      className="inline-flex items-center gap-1 rounded-lg bg-blue-600 px-2.5 py-1 text-[11px] font-semibold text-white hover:bg-blue-500"
                    >
                      <ExternalLink className="h-3 w-3" />
                      去生成 Reusable 密钥
                    </button>
                    {shareAuthKey.trim() && (
                      <button
                        type="button"
                        onClick={() => setEditingShareKey(false)}
                        className="text-[11px] font-medium text-slate-500 hover:text-slate-800 dark:text-slate-400 dark:hover:text-slate-200"
                      >
                        收起
                      </button>
                    )}
                  </div>
                </div>
                  <input
                  type="password"
                  value={shareAuthKey}
                  onChange={(e) => {
                    const v = e.target.value;
                    const looksComplete =
                      v.trim() === "" ||
                      (v.trim().startsWith("tskey-auth-") && v.trim().length >= 24);
                    void handleRegenerateShare(v, undefined, looksComplete);
                  }}
                  placeholder="在网页勾选 Reusable → Generate → Copy 即可自动捕获，或手动粘贴 tskey-auth-..."
                  className="w-full rounded-xl border border-slate-200 bg-white px-3 py-2 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-900"
                />
                {watchingClipboard && (
                  <div className="mt-1.5 flex items-center gap-1.5 text-[11px] text-emerald-700 dark:text-emerald-300">
                    <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-emerald-500" />
                    无锁自动监听中：浏览器点 Copy 后自动捕获并静默入网（零剪贴板冲突，绝不改写剪贴板）
                  </div>
                )}
                {!shareAuthKey.trim() && (
                  <p className="mt-1 text-[11px] leading-relaxed text-amber-700 dark:text-amber-300">
                    提示：留空仅支持同局域网直连；跨外网/手机热点请点右上角去生成一次 Reusable 密钥。
                  </p>
                )}
              </div>
            )}

            {/* P0: Prominent 8-Digit Short Numeric Code Box */}
            <div className="mb-3 rounded-2xl border border-blue-200/90 bg-blue-50/55 p-3.5 dark:border-blue-500/35 dark:bg-blue-500/10">
              <div className="flex items-center justify-between gap-2 text-xs">
                <span className="inline-flex items-center gap-1.5 font-semibold text-slate-900 dark:text-white">
                  <Hash className="h-4 w-4 text-blue-600" />8 位短数字连接码（零知识加密 · 阅后即焚）
                </span>
                {relaySettings.relay_url && !editingShareRelay && (
                  <button
                    type="button"
                    onClick={() => setEditingShareRelay(true)}
                    className="text-[11px] font-medium text-blue-600 hover:underline dark:text-sky-400"
                  >
                    切换盲信箱
                  </button>
                )}
              </div>

              {relaySettings.relay_url && !editingShareRelay ? (
                <div className="mt-2.5">
                  {shareShortCode && shareNowSec < shareShortCode.expires_at_unix ? (
                    <div className="flex items-center justify-between gap-3 rounded-xl border border-blue-200/80 bg-white px-4 py-3 dark:border-slate-700 dark:bg-slate-900">
                      <div>
                        <div className="font-mono text-3xl font-bold tracking-[0.22em] text-blue-700 dark:text-sky-300">
                          {shareShortCode.formatted_code}
                        </div>
                        <div className="mt-1 flex items-center gap-2 text-[11px] text-slate-500 dark:text-slate-400">
                          <span className="inline-flex items-center gap-1">
                            <Clock className="h-3 w-3 text-blue-500" />
                            剩余 {formatMmSs(shareShortCode.expires_at_unix)}
                          </span>
                          <span>· 取件一次即自动销毁</span>
                        </div>
                      </div>
                      <div className="flex flex-col gap-1.5">
                        <button
                          type="button"
                          onClick={async () => {
                            await navigator.clipboard.writeText(shareShortCode.formatted_code);
                            setCopiedShortCode(true);
                            setTimeout(() => setCopiedShortCode(false), 1800);
                            showToast("已复制 8 位数字码（5 分钟有效、阅后即焚）");
                          }}
                          className="inline-flex items-center justify-center gap-1 rounded-xl bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-blue-500"
                        >
                          {copiedShortCode ? (
                            <Check className="h-3.5 w-3.5" />
                          ) : (
                            <Copy className="h-3.5 w-3.5" />
                          )}
                          {copiedShortCode ? "已复制" : "复制 8 位码"}
                        </button>
                        <button
                          type="button"
                          disabled={publishingShareShort || !exportedBundle}
                          onClick={() =>
                            exportedBundle && void handlePublishShortCode(exportedBundle)
                          }
                          className="inline-flex items-center justify-center gap-1 rounded-xl border border-slate-200 bg-slate-50 px-3 py-1 text-[11px] font-medium text-slate-600 hover:bg-slate-100 disabled:opacity-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300"
                        >
                          <RefreshCw
                            className={`h-3 w-3 ${publishingShareShort ? "animate-spin" : ""}`}
                          />
                          重摇新码
                        </button>
                      </div>
                    </div>
                  ) : (
                    <div className="flex items-center justify-between rounded-xl border border-blue-200/70 bg-white px-3.5 py-2.5 text-xs dark:border-slate-700 dark:bg-slate-900">
                      <span className="text-slate-600 dark:text-slate-300">
                        {publishingShareShort
                          ? "正在本地 Argon2id + AES-256-GCM 加密并上传..."
                          : shareShortCode
                            ? "上次 8 位短码已过期，点击重新生成"
                            : "点击一键生成 8 位数字码"}
                      </span>
                      <button
                        type="button"
                        disabled={publishingShareShort || !exportedBundle}
                        onClick={() =>
                          exportedBundle && void handlePublishShortCode(exportedBundle)
                        }
                        className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-blue-500 disabled:opacity-50"
                      >
                        <RefreshCw
                          className={`h-3.5 w-3.5 ${publishingShareShort ? "animate-spin" : ""}`}
                        />
                        {publishingShareShort ? "生成中..." : "生成 8 位数字码"}
                      </button>
                    </div>
                  )}
                  <div className="mt-1.5 truncate font-mono text-[10px] text-slate-400">
                    盲信箱：{relaySettings.relay_url}
                  </div>
                </div>
              ) : (
                <div className="mt-2 space-y-2">
                  <p className="text-[11px] leading-relaxed text-slate-600 dark:text-slate-300">
                    填写你的盲信箱地址（Cloudflare Worker / EdgeOne / 自建 Rust `IP:8787`），即可把 300 字长码加密成 8 位数字，新电脑直接手敲连入。
                  </p>
                  <div className="flex gap-1.5">
                    <input
                      disabled={testingRelay || savingRelay}
                      value={relayUrlDraft}
                      onChange={(e) => setRelayUrlDraft(e.target.value)}
                      placeholder="https://relay.你的域名.com 或 http://IP:8787"
                      className="min-w-0 flex-1 rounded-xl border border-slate-200 bg-white px-3 py-1.5 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-900"
                    />
                    <button
                      type="button"
                      disabled={testingRelay || savingRelay}
                      onClick={async () => {
                        const saved = await handleSaveRelayConfig(relayUrlDraft, undefined, true);
                        if (saved && exportedBundle) {
                          void handlePublishShortCode(exportedBundle, saved.relay_url);
                        }
                      }}
                      className="shrink-0 rounded-xl bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-blue-500 disabled:opacity-50"
                    >
                      {testingRelay ? "测试中..." : "测试并生成 8 位码"}
                    </button>
                  </div>
                </div>
              )}

              {shareShortError && (
                <p className="mt-2 text-[11px] text-rose-500">{shareShortError}</p>
              )}
            </div>

            {/* Offline Long Code Fallback (Always Available, Zero Server Dependency) */}
            {exportedBundle && (
              <div className="rounded-xl border border-slate-200/80 bg-slate-50/70 p-3 dark:border-slate-800 dark:bg-slate-800/40">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                    <span className="font-semibold text-slate-700 dark:text-slate-200">
                      离线专属长码（零服务器兜底）
                    </span>
                    <span className="rounded-full bg-emerald-50 px-2 py-0.5 font-medium text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                      ✓ 含密码
                    </span>
                    {exportedBundle.tailscale_auth_key && (
                      <span className="rounded-full bg-blue-50 px-2 py-0.5 font-medium text-blue-700 dark:bg-blue-500/15 dark:text-sky-300">
                        ✓ 含跨网密钥
                      </span>
                    )}
                  </div>
                  <button
                    type="button"
                    onClick={() => setShowOfflineLongCode((v) => !v)}
                    className="shrink-0 text-[11px] font-medium text-slate-500 hover:text-slate-800 dark:text-slate-400 dark:hover:text-slate-200"
                  >
                    {showOfflineLongCode ? "收起内容" : "查看长码"}
                  </button>
                </div>
                {showOfflineLongCode && (
                  <pre className="mt-2 max-h-24 overflow-auto break-all whitespace-pre-wrap rounded-xl bg-slate-900 p-2.5 font-mono text-[10px] text-emerald-300">
                    {exportedShareCode || JSON.stringify(exportedBundle, null, 2)}
                  </pre>
                )}
              </div>
            )}

            <div className="mt-4 flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <button
                  onClick={() => void handleCopyBundle(false)}
                  disabled={!exportedBundle}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
                >
                  {copiedBundle ? (
                    <Check className="h-3.5 w-3.5 text-emerald-500" />
                  ) : (
                    <Copy className="h-3.5 w-3.5" />
                  )}
                  {copiedBundle ? "已复制离线长码" : "复制离线长码"}
                </button>
                {hostFullyReady && (
                  <button
                    type="button"
                    onClick={() => {
                      setShowShareModal(false);
                      setHostAuthError(null);
                      setShowHostAuthModal(true);
                    }}
                    title="查看或修改本机 6 位固定连接密码"
                    className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-medium text-slate-600 hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300"
                  >
                    <Lock className="h-3.5 w-3.5 text-emerald-600 dark:text-emerald-400" />
                    本机密码
                  </button>
                )}
              </div>
              <button
                disabled={autoJoiningHostWan}
                onClick={() => setShowShareModal(false)}
                className="rounded-xl bg-slate-900 px-4 py-2 text-xs font-semibold text-white hover:bg-slate-800 disabled:opacity-50 dark:bg-slate-700 dark:hover:bg-slate-600"
              >
                完成
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Step 3 Modals: Host Temp Invite & Cross-Internet Wizard */}
      {showHostInviteModal && (
        <HostInviteModal
          activeInvite={activeTempInvite}
          hostFullyReady={hostFullyReady}
          tailscaleOnline={Boolean(tailscaleOnline)}
          onInviteUpdated={setActiveTempInvite}
          onOpenHostEnable={() => void openHostEnableModal()}
          onShowToast={showToast}
          onClose={() => setShowHostInviteModal(false)}
        />
      )}

      {showWanModal && (
        <WanOnboardingModal
          tailscale={report?.profile.tailscale ?? null}
          primaryLanIp={primaryLanIp}
          setupProgress={hostSetupProgress}
          onOpenHostShare={() => void handleOpenShareModal()}
          onCompleted={() => void refreshAll()}
          onShowToast={showToast}
          onClose={() => setShowWanModal(false)}
        />
      )}

      {/* Drawer: WeChat/QQ-Style Direct P2P Chat + File/Folder Bubbles */}
      {activeChatPeer && (
        <ChatDrawer
          peerIp={activeChatPeer.ip}
          peerName={activeChatPeer.name}
          isOnline={
            Boolean(pingMap[activeChatPeer.ip]?.reachable) ||
            devices.some((d) => d.card.tailscale_ip === activeChatPeer.ip && d.online === true)
          }
          hasSavedPwd={hasSavedPeerPwd(activeChatPeer.ip)}
          messages={chatHistories[activeChatPeer.ip.trim().toLowerCase()] ?? []}
          dragOver={dragOverWindow}
          pendingDropItems={chatDroppedItems}
          onConsumeDropItems={() => setChatDroppedItems([])}
          fileProgress={fileProgress}
          onMessagesCleared={(ip) => {
            const key = ip.trim().toLowerCase();
            setChatHistories((prev) => ({ ...prev, [key]: [] }));
          }}
          onPasswordSaved={() => {
            void getSavedPeerPasswordHosts()
              .then(setSavedPwdHosts)
              .catch(() => {});
          }}
          onOpenFileManager={() => {
            const target = activeChatPeer;
            setActiveChatPeer(null);
            setActiveFileManagerPeer({ ip: target.ip, name: target.name });
          }}
          onShowToast={showToast}
          onClose={() => setActiveChatPeer(null)}
        />
      )}

      {/* Dual-Pane Bidirectional File Manager (ToDesk-style Local <-> Remote Disk Explorer) */}
      {activeFileManagerPeer && (
        <DualPaneFileManager
          peerIp={activeFileManagerPeer.ip}
          peerName={activeFileManagerPeer.name}
          isOnline={
            Boolean(pingMap[activeFileManagerPeer.ip]?.reachable) ||
            devices.some(
              (d) => d.card.tailscale_ip === activeFileManagerPeer.ip && d.online === true,
            )
          }
          hasSavedPwd={hasSavedPeerPwd(activeFileManagerPeer.ip)}
          dragOver={dragOverWindow}
          pendingDropItems={fmDroppedItems}
          onConsumeDropItems={() => setFmDroppedItems([])}
          onPasswordSaved={() => {
            void getSavedPeerPasswordHosts()
              .then(setSavedPwdHosts)
              .catch(() => {});
          }}
          onOpenChatFallback={() => {
            const target = activeFileManagerPeer;
            setActiveFileManagerPeer(null);
            openChatDrawer(target.ip, target.name);
          }}
          onShowToast={showToast}
          onClose={() => setActiveFileManagerPeer(null)}
        />
      )}
    </div>
  );
}
