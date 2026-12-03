import { useEffect, useMemo, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  ArrowLeft,
  Check,
  CheckCircle2,
  CloudDownload,
  Copy,
  Download,
  Eye,
  EyeOff,
  FolderArchive,
  KeyRound,
  Laptop,
  Lock,
  Monitor,
  Moon,
  MoreHorizontal,
  Pencil,
  Play,
  Plus,
  Power,
  Radio,
  RefreshCw,
  Settings2,
  Share2,
  Shield,
  ShieldAlert,
  SlidersHorizontal,
  Sun,
  TerminalSquare,
  Trash2,
  UserCheck,
  X,
  XCircle,
} from "lucide-react";
import {
  allowPairingBridgeFirewall,
  bindSunshineCredentials,
  closeOverlayPreview,
  decideIncomingPairRequest,
  exportPortableBundle,
  getHostPairingStatus,
  getMoonlightRuntimeStatus,
  installMoonlightFromLocalZip,
  installMoonlightOnline,
  isStreamActive,
  launchRdpFallback,
  loadSavedDevices,
  openOverlayPreview,
  pairHostDevice,
  pingDeviceLatency,
  previewSunshineConfDiff,
  runPreflight,
  saveDevices,
  setWindowTheme,
  smartConnectDevice,
  stopActiveStream,
  updateHostAccessPassword,
} from "../shared/api";
import type {
  CheckSeverity,
  DeviceCard,
  DownloadProgressEvent,
  HostPairingStatusView,
  IncomingPairApproval,
  MoonlightRuntimeStatus,
  PairLaunchInfo,
  PortableClientBundle,
  PreflightReport,
  StreamStateEvent,
  SunshineDiffPreview,
  TailscalePeerSummary,
  TailscalePingResult,
} from "../shared/types";

type PageView = "home" | "diagnostics";
type QualityPreset = "smooth" | "office" | "ultra";

const QUALITY_PRESETS: Record<
  QualityPreset,
  { label: string; bitrateKbps: number; yuv444: boolean; desc: string }
> = {
  smooth: {
    label: "流畅",
    bitrateKbps: 25000,
    yuv444: false,
    desc: "省带宽，适合弱网",
  },
  office: {
    label: "超清办公",
    bitrateKbps: 60000,
    yuv444: true,
    desc: "文字锐利 1:1 对齐（推荐）",
  },
  ultra: {
    label: "极致",
    bitrateKbps: 90000,
    yuv444: true,
    desc: "最高码率与清晰度",
  },
};

function presetFromCard(card: DeviceCard): QualityPreset {
  if (!card.yuv444 || card.bitrate_kbps <= 35000) return "smooth";
  if (card.bitrate_kbps >= 80000) return "ultra";
  return "office";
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
  const [showImportModal, setShowImportModal] = useState(false);
  const [showShareModal, setShowShareModal] = useState(false);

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

  // Host password & Sunshine binding modal
  const [showHostAuthModal, setShowHostAuthModal] = useState(false);
  const [showPwdPlain, setShowPwdPlain] = useState(false);
  const [customHostPwd, setCustomHostPwd] = useState("");
  const [sunshineUser, setSunshineUser] = useState("");
  const [sunshinePass, setSunshinePass] = useState("");
  const [hostAuthError, setHostAuthError] = useState<string | null>(null);
  const [bindingSunshine, setBindingSunshine] = useState(false);
  const [copiedHostPwd, setCopiedHostPwd] = useState(false);

  // Moonlight fallback setup modal (only if auto-download fails or opened from Diagnostics)
  const [showRuntimeModal, setShowRuntimeModal] = useState(false);
  const [localZipInput, setLocalZipInput] = useState("");
  const [installingRuntime, setInstallingRuntime] = useState(false);
  const [downloadProgress, setDownloadProgress] = useState<DownloadProgressEvent | null>(null);
  const [runtimeError, setRuntimeError] = useState<string | null>(null);

  // Manual 4-digit PIN fallback modal
  const [pairInfo, setPairInfo] = useState<{ host: string; pin: string; note?: string } | null>(
    null,
  );

  // Add / Edit Device form state
  const [newName, setNewName] = useState("");
  const [newIp, setNewIp] = useState("");
  const [newMaxHz, setNewMaxHz] = useState("120");

  // Import / Export bundle state
  const [importText, setImportText] = useState("");
  const [importError, setImportError] = useState<string | null>(null);
  const [shareAuthKey, setShareAuthKey] = useState("");
  const [exportedBundle, setExportedBundle] = useState<PortableClientBundle | null>(null);
  const [copiedBundle, setCopiedBundle] = useState(false);
  const [copiedRules, setCopiedRules] = useState(false);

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
      const [preflightRes, stored, rt, active, pairing] = await Promise.all([
        runPreflight(),
        loadSavedDevices().catch(() => [] as DeviceCard[]),
        getMoonlightRuntimeStatus().catch(() => null),
        isStreamActive().catch(() => false),
        getHostPairingStatus().catch(() => null),
      ]);
      setReport(preflightRes);
      setSavedCards(stored);
      setRuntimeStatus(rt);
      setHostPairing(pairing);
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
    const closeMenus = () => setOpenMenuIp(null);
    window.addEventListener("click", closeMenus);

    return () => {
      window.removeEventListener("click", closeMenus);
      void unlistenStream.then((fn) => fn());
      void unlistenRuntimeReady.then((fn) => fn());
      void unlistenProgress.then((fn) => fn());
      void unlistenIncomingPair.then((fn) => fn());
    };
  }, []);

  const devices = useMemo<MergedDevice[]>(() => {
    const peers = report?.profile.tailscale.peers ?? [];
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
          bitrate_kbps: 60000,
          yuv444: true,
          rdp_fallback_enabled: true,
        },
        isManual: false,
        online: p.online,
        connectionKind: p.connection_kind,
      });
    }

    return result;
  }, [savedCards, report]);

  const tailscaleOnline =
    report?.profile.tailscale.installed &&
    report?.profile.tailscale.backend_state === "Running";

  const hostReady =
    Boolean(report?.profile.sunshine.installed) &&
    Boolean(report?.profile.sunshine.all_required_ports_open) &&
    Boolean(tailscaleOnline);

  const blockingAlert = useMemo<string | null>(() => {
    if (!report) return null;
    if (report.profile.proxy.fake_ip_hijack_detected) {
      return "检测到代理软件拦截了组网域名，可能导致无法直连。请点右上角「高级诊断」一键复制避让规则。";
    }
    if (!report.profile.tailscale.installed) {
      return "本机尚未安装组网组件（Tailscale），暂时无法自动发现其他电脑。";
    }
    if (report.profile.tailscale.backend_state !== "Running") {
      return "组网服务尚未登录或未运行，请先启动并登录 Tailscale。";
    }
    return null;
  }, [report]);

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
    await upsertCard({
      ...item.card,
      bitrate_kbps: spec.bitrateKbps,
      yuv444: spec.yuv444,
    });
  };

  const openAddDeviceDialog = (existing?: DeviceCard) => {
    if (existing) {
      setEditingCard(existing);
      setNewName(existing.name);
      setNewIp(existing.tailscale_ip);
      setNewMaxHz(String(existing.host_max_refresh_hz));
    } else {
      setEditingCard(null);
      setNewName("");
      setNewIp("");
      setNewMaxHz("120");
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
          bitrate_kbps: 60000,
          yuv444: true,
          rdp_fallback_enabled: true,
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
  };

  const handleDeleteCard = async (ip: string) => {
    const next = savedCards.filter((c) => c.tailscale_ip !== ip);
    setSavedCards(next);
    await saveDevices(next);
  };

  const handleImportBundle = async () => {
    setImportError(null);
    try {
      const parsed = JSON.parse(importText) as PortableClientBundle;
      if (!parsed.device?.tailscale_ip) {
        setImportError("配置内容缺少设备地址，请确认复制的是完整的 FineDesk 连接配置。");
        return;
      }
      await upsertCard(parsed.device);
      setImportText("");
      setShowImportModal(false);
      showToast(`已导入设备「${parsed.device.name}」`);
    } catch {
      setImportError("格式无法识别，请粘贴完整的 JSON 连接配置。");
    }
  };

  const handleOpenShareModal = async () => {
    setShowShareModal(true);
    setCopiedBundle(false);
    await handleRegenerateShare(shareAuthKey);
  };

  const handleRegenerateShare = async (authKeyVal: string) => {
    setShareAuthKey(authKeyVal);
    if (!report) return;
    const hostCard: DeviceCard = {
      id: `host-${report.profile.hostname}`,
      name: report.profile.tailscale.self_hostname || report.profile.hostname,
      tailscale_ip: report.profile.tailscale.self_ipv4 || "100.64.0.1",
      app_name: "Desktop",
      host_max_refresh_hz: report.profile.primary_max_refresh_hz || 120,
      preferred_width: 1920,
      preferred_height: 1080,
      target_fps: report.recommended_client_fps || 120,
      bitrate_kbps: 60000,
      yuv444: true,
      rdp_fallback_enabled: report.profile.rdp.enabled_in_registry,
    };
    const bundle = await exportPortableBundle(
      hostCard,
      authKeyVal.trim() ? authKeyVal.trim() : null,
    );
    setExportedBundle(bundle);
  };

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
      setConnectModalError("请输入对方 FineDesk 显示的连接密码");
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
        showToast(`首次验证成功，正在进入 ${passwordModal.card.name} 桌面！`);
      } else if (res.outcome === "manual_pin_fallback") {
        setPasswordModal(null);
        setPairInfo({
          host: passwordModal.card.name,
          pin: res.pin,
          note: "对方 FineDesk 尚未开启免浏览器自动配对，请在对方 Sunshine 页面输入下方 4 位数字，输完后本机将自动进入桌面：",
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

  const handleBindSunshine = async () => {
    setHostAuthError(null);
    setBindingSunshine(true);
    try {
      const updated = await bindSunshineCredentials(sunshineUser, sunshinePass);
      setHostPairing(updated);
      setSunshinePass("");
      showToast("已绑定本机 Sunshine，其他电脑现在可凭连接密码免浏览器秒连！");
    } catch (err) {
      setHostAuthError(String(err));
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

  const handleAllowFirewall = async () => {
    try {
      await allowPairingBridgeFirewall();
      showToast("已触发仅限 Tailscale 内网的 47995 端口放行");
    } catch (err) {
      showToast(String(err), true);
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

  const handleInstallFromLocal = async (zipOverride?: string) => {
    const path = (zipOverride ?? localZipInput).trim();
    if (!path) {
      setRuntimeError("请输入本地 MoonlightPortable 压缩包的完整路径。");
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
        const kindText = res.connection_kind === "direct_p2p" ? "直连" : "中继";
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

  const handleCopyBundle = async () => {
    if (!exportedBundle) return;
    await navigator.clipboard.writeText(JSON.stringify(exportedBundle, null, 2));
    setCopiedBundle(true);
    setTimeout(() => setCopiedBundle(false), 1800);
  };

  const handleCopyRules = async () => {
    const snippet = report?.profile.proxy.recommended_rules_snippet;
    if (!snippet) return;
    await navigator.clipboard.writeText(snippet);
    setCopiedRules(true);
    setTimeout(() => setCopiedRules(false), 1800);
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
          <button
            onClick={() => setView("diagnostics")}
            title="点击查看组网与环境详情"
            className={`inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-xs font-medium transition ${
              tailscaleOnline
                ? "bg-emerald-50 text-emerald-700 hover:bg-emerald-100 dark:bg-emerald-500/15 dark:text-emerald-300"
                : "bg-amber-50 text-amber-700 hover:bg-amber-100 dark:bg-amber-500/15 dark:text-amber-300"
            }`}
          >
            <span
              className={`h-2 w-2 rounded-full ${
                tailscaleOnline ? "bg-emerald-500" : "bg-amber-500"
              }`}
            />
            {tailscaleOnline ? "组网就绪" : "待连接组网"}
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
            高级诊断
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
          <div className="mx-auto max-w-3xl px-6 py-7">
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
              <div className="mb-5 flex items-center justify-between rounded-2xl border border-blue-200 bg-blue-50 px-4 py-3 text-xs text-blue-800 dark:border-blue-500/30 dark:bg-blue-500/15 dark:text-blue-200">
                <div className="flex items-center gap-2.5">
                  <span className="h-2 w-2 animate-pulse rounded-full bg-blue-500" />
                  <span>
                    正在远程连接 <strong>{streamingState.host_name}</strong>（{streamingState.host_ip}
                    ）· 鼠标移至屏幕顶部正中可呼出隐形控制条
                  </span>
                </div>
                <button
                  onClick={handleStopStream}
                  className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-rose-600 px-3 py-1 text-xs font-medium text-white hover:bg-rose-500"
                >
                  <Power className="h-3.5 w-3.5" />
                  断开连接
                </button>
              </div>
            )}

            {/* Gentle alert banner ONLY when a real blocking issue exists */}
            {blockingAlert && (
              <div className="mb-5 flex items-center justify-between gap-3 rounded-2xl border border-amber-200 bg-amber-50/90 px-4 py-3 text-xs text-amber-800 dark:border-amber-500/30 dark:bg-amber-500/10 dark:text-amber-200">
                <div className="flex items-center gap-2.5">
                  <AlertTriangle className="h-4 w-4 shrink-0 text-amber-500" />
                  <span>{blockingAlert}</span>
                </div>
                <button
                  onClick={() => setView("diagnostics")}
                  className="shrink-0 rounded-lg bg-amber-600 px-2.5 py-1 text-xs font-medium text-white hover:bg-amber-500"
                >
                  去处理
                </button>
              </div>
            )}

            {/* Section Header */}
            <div className="mb-4 flex items-center justify-between">
              <div className="flex items-center gap-2.5">
                <h1 className="text-lg font-semibold text-slate-900 dark:text-white">我的设备</h1>
                <span className="rounded-full bg-slate-200/80 px-2 py-0.5 text-xs font-medium text-slate-600 dark:bg-slate-800 dark:text-slate-300">
                  {devices.length}
                </span>
              </div>

              <div className="flex items-center gap-2">
                <button
                  onClick={() => setShowImportModal(true)}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 shadow-2xs transition hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-200 dark:hover:bg-slate-800"
                >
                  <Download className="h-3.5 w-3.5" />
                  导入配置
                </button>
                <button
                  onClick={() => openAddDeviceDialog()}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-1.5 text-xs font-medium text-white shadow-2xs transition hover:bg-blue-500"
                >
                  <Plus className="h-3.5 w-3.5" />
                  添加电脑
                </button>
              </div>
            </div>

            {/* Device Cards List */}
            {devices.length === 0 ? (
              <div className="rounded-2xl border border-dashed border-slate-300 bg-white/70 px-6 py-12 text-center dark:border-slate-800 dark:bg-slate-900/40">
                <div className="mx-auto mb-3 flex h-12 w-12 items-center justify-center rounded-2xl bg-blue-50 text-blue-600 dark:bg-blue-500/15 dark:text-blue-400">
                  <Monitor className="h-6 w-6" />
                </div>
                <div className="text-sm font-medium text-slate-800 dark:text-slate-200">
                  还没有可连接的电脑
                </div>
                <p className="mt-1 text-xs text-slate-500 dark:text-slate-400">
                  在另一台电脑安装 FineDesk 并登录同一 Tailscale 账号后，它会自动出现在这里。
                </p>
              </div>
            ) : (
              <div className="space-y-3">
                {devices.map((item) => {
                  const preset = presetFromCard(item.card);
                  const ping = pingMap[item.card.tailscale_ip];
                  const isOnline = ping ? ping.reachable : item.online === true;
                  const connKind = ping?.reachable ? ping.connection_kind : item.connectionKind;
                  const isConnecting = connectingIp === item.card.tailscale_ip;

                  const statusLabel =
                    ping && ping.reachable
                      ? `${connKind === "direct_p2p" ? "直连" : "中继"} ${ping.latency_ms ?? ""}ms`
                      : item.online === false
                        ? "当前离线"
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
                      className="relative flex items-center justify-between gap-4 rounded-2xl border border-slate-200/85 bg-white px-5 py-4 shadow-[0_1px_3px_rgba(15,23,42,0.03)] transition hover:border-blue-300/80 hover:shadow-sm dark:border-slate-800 dark:bg-slate-900/80 dark:hover:border-blue-500/40"
                    >
                      <div className="flex min-w-0 items-center gap-3.5">
                        <div
                          className={`flex h-11 w-11 shrink-0 items-center justify-center rounded-xl ${
                            isOnline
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
                            <span
                              className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium ${
                                isOnline
                                  ? "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300"
                                  : "bg-slate-100 text-slate-500 dark:bg-slate-800 dark:text-slate-400"
                              }`}
                            >
                              <span
                                className={`h-1.5 w-1.5 rounded-full ${
                                  isOnline ? "bg-emerald-500" : "bg-slate-400"
                                }`}
                              />
                              {statusLabel}
                            </span>
                          </div>
                          <div className="mt-0.5 text-xs text-slate-500 dark:text-slate-400">
                            {item.card.tailscale_ip} · {QUALITY_PRESETS[preset].desc}
                          </div>
                        </div>
                      </div>

                      <div className="flex shrink-0 items-center gap-2">
                        <div className="flex rounded-xl bg-slate-100 p-0.5 text-[11px] dark:bg-slate-800/90">
                          {(["smooth", "office", "ultra"] as QualityPreset[]).map((key) => (
                            <button
                              key={key}
                              onClick={() => handleChangePreset(item, key)}
                              className={`rounded-lg px-2.5 py-1 font-medium transition ${
                                preset === key
                                  ? "bg-white text-slate-900 shadow-2xs dark:bg-slate-700 dark:text-white"
                                  : "text-slate-500 hover:text-slate-800 dark:text-slate-400 dark:hover:text-slate-200"
                              }`}
                            >
                              {QUALITY_PRESETS[key].label}
                            </button>
                          ))}
                        </div>

                        <button
                          onClick={() => handleSmartConnect(item.card)}
                          disabled={isConnecting}
                          className={`inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold transition disabled:opacity-60 ${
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
                          {isConnecting ? "准备中..." : "连接桌面"}
                        </button>

                        <div className="relative">
                          <button
                            onClick={(e) => {
                              e.stopPropagation();
                              setOpenMenuIp((cur) =>
                                cur === item.card.tailscale_ip ? null : item.card.tailscale_ip,
                              );
                            }}
                            title="更多操作"
                            className="rounded-lg p-2 text-slate-400 transition hover:bg-slate-100 hover:text-slate-700 dark:hover:bg-slate-800 dark:hover:text-slate-200"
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
                              <button
                                onClick={() => {
                                  setOpenMenuIp(null);
                                  openAddDeviceDialog(item.card);
                                }}
                                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-slate-700 hover:bg-slate-100 dark:text-slate-200 dark:hover:bg-slate-800"
                              >
                                <Pencil className="h-3.5 w-3.5 text-slate-400" />
                                修改备注与刷新率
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

            <p className="mt-4 text-center text-xs text-slate-400 dark:text-slate-500">
              点击「连接桌面」自动完成引擎准备与首次密码验证，后续永远一键直连。
            </p>
          </div>
        ) : (
          /* Diagnostics Page */
          <div className="mx-auto max-w-3xl space-y-5 px-6 py-6">
            <div className="flex items-center justify-between">
              <div>
                <h1 className="text-lg font-semibold text-slate-900 dark:text-white">
                  高级诊断与底层配置
                </h1>
                <p className="mt-0.5 text-xs text-slate-500 dark:text-slate-400">
                  以下底层防坑参数均由系统自动维护，仅在排查网络或画质异常时查看即可
                </p>
              </div>
              <button
                onClick={refreshAll}
                className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-200"
              >
                <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
                重新检测
              </button>
            </div>

            <div className="flex items-center justify-between rounded-2xl border border-slate-200/85 bg-white p-4 dark:border-slate-800 dark:bg-slate-900/70">
              <div>
                <div className="text-sm font-semibold text-slate-900 dark:text-white">
                  主控端解码引擎（Moonlight Portable {runtimeStatus?.locked_version ?? "v6.2.0"}）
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
                          Sunshine 配置文件状态
                        </div>
                        <div className="font-mono text-[11px] text-slate-400">
                          {diffPreview.target_path}
                        </div>
                      </div>
                      <span className="rounded-full bg-emerald-50 px-2.5 py-0.5 text-xs font-medium text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                        {diffPreview.diff_lines.length === 0
                          ? "已达最佳基线"
                          : `${diffPreview.diff_lines.length} 项待优化`}
                      </span>
                    </div>
                    <pre className="max-h-36 overflow-auto rounded-xl bg-slate-900 p-3 font-mono text-xs text-emerald-300">
                      {diffPreview.diff_lines.length > 0
                        ? diffPreview.diff_lines.join("\n")
                        : "当前 sunshine.conf 已完全符合 1:1 超清画质基线。"}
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

      {/* Bottom Clean Host Status Bar (with ToDesk-style Access Password Pill) */}
      <footer className="flex h-16 shrink-0 items-center justify-between border-t border-slate-200/80 bg-white/95 px-6 backdrop-blur-md dark:border-slate-800/80 dark:bg-slate-900/90">
        <div className="flex min-w-0 items-center gap-3">
          <span
            className={`h-2.5 w-2.5 shrink-0 rounded-full ${
              hostReady ? "bg-emerald-500 shadow-[0_0_8px_rgba(16,185,129,0.5)]" : "bg-amber-400"
            }`}
          />
          <div className="min-w-0">
            <div className="truncate text-xs font-semibold text-slate-800 dark:text-slate-100">
              {hostReady ? "本机可被远程连接" : "本机尚未开启被控"}
            </div>
            <div className="truncate text-[11px] text-slate-500 dark:text-slate-400">
              {report
                ? `${report.profile.tailscale.self_hostname || report.profile.hostname} · ${
                    report.profile.tailscale.self_ipv4 ?? "未入网"
                  } · ${report.profile.primary_max_refresh_hz}Hz`
                : "检测中..."}
            </div>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {/* ToDesk-style Host Access Password Pill */}
          <button
            onClick={() => {
              setHostAuthError(null);
              setShowHostAuthModal(true);
            }}
            className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-slate-50 px-3 py-1.5 text-xs font-medium text-slate-700 transition hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800/90 dark:text-slate-200 dark:hover:bg-slate-800"
          >
            <Lock
              className={`h-3.5 w-3.5 ${
                hostPairing?.sunshine_bound ? "text-emerald-500" : "text-amber-500"
              }`}
            />
            <span>连接密码</span>
            <span className="font-mono font-semibold text-slate-900 dark:text-white">
              {hostPairing?.sunshine_bound
                ? showPwdPlain
                  ? hostPairing.access_password
                  : "••••••"
                : "待启用"}
            </span>
          </button>

          <button
            onClick={handleToggleOverlay}
            className={`inline-flex items-center gap-1.5 rounded-xl px-2.5 py-1.5 text-xs font-medium transition ${
              overlayVisible
                ? "bg-rose-50 text-rose-600 hover:bg-rose-100 dark:bg-rose-500/15 dark:text-rose-300"
                : "text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
            }`}
          >
            <SlidersHorizontal className="h-3.5 w-3.5" />
            {overlayVisible ? "关悬浮条" : "顶边条"}
          </button>

          <button
            onClick={handleOpenShareModal}
            className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 shadow-2xs transition hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-100 dark:hover:bg-slate-700"
          >
            <Share2 className="h-3.5 w-3.5" />
            分享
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
                  输入对方电脑 FineDesk 底部显示的<strong>连接密码</strong>，验证一次后以后永远一键直连。
                </p>

                <input
                  type="password"
                  autoFocus
                  disabled={waitingHostApproval}
                  value={connectPwdInput}
                  onChange={(e) => setConnectPwdInput(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !waitingHostApproval) {
                      void handleSubmitConnectPassword(false);
                    }
                  }}
                  placeholder="请输入连接密码"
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
                    ? "对方已打开 FineDesk，但尚未在底部「连接密码」中启用一键免浏览器授权。"
                    : "未检测到对方打开 FineDesk 免浏览器配对服务（或被防火墙拦截 47995 端口）。"}
                </p>
                <p className="mt-2 text-xs text-slate-500 dark:text-slate-400">
                  你可以先在对方电脑的 FineDesk 底部点「连接密码」启用；或者点下方按钮走传统 4 位 PIN 配对（输完会自动进桌面）：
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

      {/* Modal: Host Access Password & Local Sunshine Authorization */}
      {showHostAuthModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="w-full max-w-md rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
            <div className="mb-3 flex items-center justify-between">
              <h2 className="text-base font-semibold">本机免浏览器连接密码</h2>
              <button
                onClick={() => setShowHostAuthModal(false)}
                className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800"
              >
                <X className="h-4 w-4" />
              </button>
            </div>

            <p className="text-xs leading-relaxed text-slate-500 dark:text-slate-400">
              开启后，其他电脑首次连接本机时只需输入下方密码（或在本机点一次「允许」），彻底告别打开浏览器输 PIN。
            </p>

            {/* Step 1: 6-digit password box */}
            <div className="mt-3.5 rounded-xl border border-slate-200 bg-slate-50 p-3.5 dark:border-slate-800 dark:bg-slate-800/60">
              <div className="mb-2 flex items-center justify-between text-xs">
                <span className="font-medium text-slate-700 dark:text-slate-200">
                  本机连接密码（仅限 Tailscale 内网校验）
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

            {/* Step 2: One-time bind local Sunshine account */}
            <div className="mt-3.5 rounded-xl border border-slate-200 p-3.5 dark:border-slate-800">
              <div className="mb-2 flex items-center justify-between">
                <span className="text-xs font-semibold text-slate-800 dark:text-slate-100">
                  授权 FineDesk 代理本机 Sunshine 配对
                </span>
                <span
                  className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${
                    hostPairing?.sunshine_bound
                      ? "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300"
                      : "bg-amber-50 text-amber-700 dark:bg-amber-500/15 dark:text-amber-300"
                  }`}
                >
                  {hostPairing?.sunshine_bound ? "已绑定生效" : "未绑定（只需填一次）"}
                </span>
              </div>
              <div className="grid grid-cols-2 gap-2">
                <input
                  value={sunshineUser}
                  onChange={(e) => setSunshineUser(e.target.value)}
                  placeholder="Sunshine 用户名"
                  className="rounded-xl border border-slate-200 bg-slate-50 px-3 py-1.5 text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
                />
                <input
                  type="password"
                  value={sunshinePass}
                  onChange={(e) => setSunshinePass(e.target.value)}
                  placeholder="Sunshine 密码"
                  className="rounded-xl border border-slate-200 bg-slate-50 px-3 py-1.5 text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
                />
              </div>
              <div className="mt-2.5 flex items-center justify-between gap-2">
                <button
                  onClick={handleAllowFirewall}
                  className="inline-flex items-center gap-1 text-[11px] font-medium text-slate-500 hover:text-blue-600 dark:text-slate-400 dark:hover:text-sky-400"
                >
                  <Shield className="h-3.5 w-3.5" />
                  放行 Tailscale 内网配对端口(47995)
                </button>
                <button
                  disabled={bindingSunshine}
                  onClick={handleBindSunshine}
                  className="rounded-xl bg-blue-600 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-blue-500 disabled:opacity-60"
                >
                  {bindingSunshine ? "验证中..." : "验证并绑定"}
                </button>
              </div>
            </div>

            {hostAuthError && (
              <div className="mt-2.5 rounded-xl bg-rose-50 p-2.5 text-xs text-rose-600 dark:bg-rose-500/15 dark:text-rose-300">
                {hostAuthError}
              </div>
            )}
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
              正常情况下 FineDesk 会静默自动准备 Moonlight Portable；若离线环境需要手动覆盖，可在此导入。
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
                      placeholder="输入本地 MoonlightPortable-x64-6.2.0.zip 路径"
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
              {pairInfo.note ?? "请在被控电脑的 Sunshine 界面输入下方 4 位配对码，完成后会自动进入桌面："}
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
                  Tailscale 地址
                </label>
                <input
                  value={newIp}
                  onChange={(e) => setNewIp(e.target.value)}
                  placeholder="例如：100.68.249.16"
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

      {/* Modal: Import Bundle */}
      {showImportModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="w-full max-w-md rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
            <div className="mb-3 flex items-center justify-between">
              <h2 className="text-base font-semibold">导入连接配置</h2>
              <button
                onClick={() => setShowImportModal(false)}
                className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <p className="mb-3 text-xs text-slate-500 dark:text-slate-400">
              粘贴从被控电脑「分享」复制的配置内容，即可一键添加设备与最佳画质参数。
            </p>
            <textarea
              rows={6}
              value={importText}
              onChange={(e) => setImportText(e.target.value)}
              placeholder='{"schema_version": 1, ...}'
              className="w-full rounded-xl border border-slate-200 bg-slate-50 p-3 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
            />
            {importError && <p className="mt-2 text-xs text-rose-500">{importError}</p>}
            <div className="mt-4 flex justify-end gap-2">
              <button
                onClick={() => setShowImportModal(false)}
                className="rounded-xl px-4 py-2 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
              >
                取消
              </button>
              <button
                onClick={handleImportBundle}
                className="rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-500"
              >
                立即导入
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Modal: Share This PC Bundle */}
      {showShareModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="w-full max-w-lg rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
            <div className="mb-3 flex items-center justify-between">
              <h2 className="text-base font-semibold">分享本机给其他电脑连接</h2>
              <button
                onClick={() => setShowShareModal(false)}
                className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <p className="mb-3 text-xs text-slate-500 dark:text-slate-400">
              将下方配置复制到你的笔记本 FineDesk「导入配置」中，即可自动对齐本机 120Hz 与超清文字参数。
            </p>
            <div className="mb-3">
              <label className="mb-1 block text-xs font-medium text-slate-600 dark:text-slate-300">
                可选：附带 Tailscale AuthKey（免登录一键入网，仅限自己使用）
              </label>
              <input
                type="password"
                value={shareAuthKey}
                onChange={(e) => handleRegenerateShare(e.target.value)}
                placeholder="不填则仅导出设备与画质配置（推荐）"
                className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
              />
            </div>
            {exportedBundle && (
              <>
                <div
                  className={`mb-2.5 rounded-xl px-3 py-2 text-xs ${
                    exportedBundle.tailscale_auth_key
                      ? "bg-rose-50 text-rose-700 dark:bg-rose-500/15 dark:text-rose-300"
                      : "bg-slate-100 text-slate-600 dark:bg-slate-800 dark:text-slate-300"
                  }`}
                >
                  {exportedBundle.security_warning}
                </div>
                <pre className="max-h-44 overflow-auto rounded-xl bg-slate-900 p-3 font-mono text-[11px] text-emerald-300">
                  {JSON.stringify(exportedBundle, null, 2)}
                </pre>
              </>
            )}
            <div className="mt-4 flex justify-end gap-2">
              <button
                onClick={() => setShowShareModal(false)}
                className="rounded-xl px-4 py-2 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
              >
                关闭
              </button>
              <button
                onClick={handleCopyBundle}
                className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-500"
              >
                {copiedBundle ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
                {copiedBundle ? "已复制配置" : "复制连接配置"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
