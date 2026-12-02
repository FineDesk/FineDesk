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
  FolderArchive,
  KeyRound,
  Laptop,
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
  ShieldAlert,
  SlidersHorizontal,
  Sun,
  TerminalSquare,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import {
  closeOverlayPreview,
  exportPortableBundle,
  getMoonlightRuntimeStatus,
  installMoonlightFromLocalZip,
  installMoonlightOnline,
  isStreamActive,
  launchManagedStream,
  launchRdpFallback,
  loadSavedDevices,
  openOverlayPreview,
  pairHostDevice,
  pingDeviceLatency,
  previewSunshineConfDiff,
  runPreflight,
  saveDevices,
  setWindowTheme,
  stopActiveStream,
} from "../shared/api";
import type {
  CheckSeverity,
  DeviceCard,
  DownloadProgressEvent,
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
  const [loading, setLoading] = useState(true);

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

  // Moonlight first-time setup modal
  const [setupModalCard, setSetupModalCard] = useState<DeviceCard | null>(null);
  const [showRuntimeModal, setShowRuntimeModal] = useState(false);
  const [localZipInput, setLocalZipInput] = useState("");
  const [installingRuntime, setInstallingRuntime] = useState(false);
  const [downloadProgress, setDownloadProgress] = useState<DownloadProgressEvent | null>(null);
  const [runtimeError, setRuntimeError] = useState<string | null>(null);

  // Pairing modal
  const [pairInfo, setPairInfo] = useState<PairLaunchInfo | null>(null);

  // Add / Edit Device form state
  const [newName, setNewName] = useState("");
  const [newIp, setNewIp] = useState("");
  const [newMaxHz, setNewMaxHz] = useState("120");

  // Import bundle form state
  const [importText, setImportText] = useState("");
  const [importError, setImportError] = useState<string | null>(null);

  // Export bundle state
  const [shareAuthKey, setShareAuthKey] = useState("");
  const [exportedBundle, setExportedBundle] = useState<PortableClientBundle | null>(null);
  const [copiedBundle, setCopiedBundle] = useState(false);
  const [copiedRules, setCopiedRules] = useState(false);

  const showToast = (text: string, isError = false) => {
    setToastMsg({ text, isError });
    setTimeout(() => {
      setToastMsg((cur) => (cur?.text === text ? null : cur));
    }, 3600);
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
      const [preflightRes, stored, rt, active] = await Promise.all([
        runPreflight(),
        loadSavedDevices().catch(() => [] as DeviceCard[]),
        getMoonlightRuntimeStatus().catch(() => null),
        isStreamActive().catch(() => false),
      ]);
      setReport(preflightRes);
      setSavedCards(stored);
      setRuntimeStatus(rt);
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
      if (!ev.payload.streaming) {
        setOverlayVisible(false);
      }
    });
    const unlistenProgress = listen<DownloadProgressEvent>(
      "runtime://moonlight-progress",
      (ev) => {
        setDownloadProgress(ev.payload);
      },
    );
    const closeMenus = () => setOpenMenuIp(null);
    window.addEventListener("click", closeMenus);

    return () => {
      window.removeEventListener("click", closeMenus);
      void unlistenStream.then((fn) => fn());
      void unlistenProgress.then((fn) => fn());
    };
  }, []);

  // Merge user-saved cards with auto-discovered Tailscale peers on the same account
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

  const handleConnectClick = async (card: DeviceCard) => {
    if (!runtimeStatus?.ready) {
      setRuntimeError(null);
      setDownloadProgress(null);
      setSetupModalCard(card);
      setShowRuntimeModal(true);
      return;
    }

    try {
      const cfg = await launchManagedStream(card);
      const note =
        cfg.adjustments_notes.length > 0 ? `（${cfg.adjustments_notes[0]}）` : "";
      showToast(`已发起连接 ${card.name} · ${cfg.width}×${cfg.height} @ ${cfg.fps}Hz${note}`);
    } catch (err) {
      const msg = String(err);
      if (msg.includes("MOONLIGHT_NOT_READY")) {
        setSetupModalCard(card);
        setShowRuntimeModal(true);
      } else {
        showToast(msg, true);
      }
    }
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
      if (setupModalCard) {
        const target = setupModalCard;
        setSetupModalCard(null);
        await handleConnectClick(target);
      }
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
      if (setupModalCard) {
        const target = setupModalCard;
        setSetupModalCard(null);
        await handleConnectClick(target);
      }
    } catch (err) {
      setRuntimeError(String(err));
    } finally {
      setInstallingRuntime(false);
    }
  };

  const handlePairDevice = async (card: DeviceCard) => {
    if (!runtimeStatus?.ready) {
      setSetupModalCard(null);
      setShowRuntimeModal(true);
      return;
    }
    try {
      const info = await pairHostDevice(card.tailscale_ip);
      setPairInfo(info);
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
                        {/* Friendly 3-tier quality switcher */}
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
                          onClick={() => handleConnectClick(item.card)}
                          className={`inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold transition ${
                            isOnline || item.online === null
                              ? "bg-blue-600 text-white shadow-2xs hover:bg-blue-500"
                              : "bg-slate-100 text-slate-600 hover:bg-slate-200 dark:bg-slate-800 dark:text-slate-300 dark:hover:bg-slate-700"
                          }`}
                        >
                          <Play className="h-3.5 w-3.5 fill-current" />
                          连接桌面
                        </button>

                        {/* Compact "..." dropdown menu keeps cards ultra clean */}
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
                                  void handlePairDevice(item.card);
                                }}
                                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-slate-700 hover:bg-slate-100 dark:text-slate-200 dark:hover:bg-slate-800"
                              >
                                <KeyRound className="h-3.5 w-3.5 text-blue-500" />
                                首次配对（4位PIN）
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
              同一 Tailscale 账号下的其他电脑会自动同步显示；画质与刷新率由 FineDesk 在连接时自动对齐。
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

            {/* Moonlight Runtime Card inside Diagnostics */}
            <div className="flex items-center justify-between rounded-2xl border border-slate-200/85 bg-white p-4 dark:border-slate-800 dark:bg-slate-900/70">
              <div>
                <div className="text-sm font-semibold text-slate-900 dark:text-white">
                  主控端解码引擎（Moonlight Portable {runtimeStatus?.locked_version ?? "v6.2.0"}）
                </div>
                <div className="mt-0.5 text-xs text-slate-500 dark:text-slate-400">
                  {runtimeStatus?.ready
                    ? `已就绪 · ${runtimeStatus.runtime_dir}`
                    : "尚未部署便携引擎（首次点击连接电脑时会自动引导一键校验安装）"}
                </div>
              </div>
              <button
                onClick={() => {
                  setSetupModalCard(null);
                  setRuntimeError(null);
                  setShowRuntimeModal(true);
                }}
                className="rounded-xl border border-slate-200 bg-slate-50 px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
              >
                {runtimeStatus?.ready ? "重新导入 / 覆盖" : "立即部署引擎"}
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

      {/* Bottom Clean Host Status Bar */}
      <footer className="flex h-16 shrink-0 items-center justify-between border-t border-slate-200/80 bg-white/95 px-6 backdrop-blur-md dark:border-slate-800/80 dark:bg-slate-900/90">
        <div className="flex items-center gap-3">
          <span
            className={`h-2.5 w-2.5 rounded-full ${
              hostReady ? "bg-emerald-500 shadow-[0_0_8px_rgba(16,185,129,0.5)]" : "bg-amber-400"
            }`}
          />
          <div>
            <div className="text-xs font-semibold text-slate-800 dark:text-slate-100">
              {hostReady ? "本机已就绪，可被其他电脑远程连接" : "本机尚未完成被控端就绪配置"}
            </div>
            <div className="text-[11px] text-slate-500 dark:text-slate-400">
              {report
                ? `${report.profile.tailscale.self_hostname || report.profile.hostname} · ${
                    report.profile.tailscale.self_ipv4 ?? "未分配组网 IP"
                  } · 支持最高 ${report.profile.primary_max_refresh_hz}Hz 超清画质`
                : "正在检测本机状态..."}
            </div>
          </div>
        </div>

        <div className="flex items-center gap-2">
          <button
            onClick={handleToggleOverlay}
            className={`inline-flex items-center gap-1.5 rounded-xl px-3 py-1.5 text-xs font-medium transition ${
              overlayVisible
                ? "bg-rose-50 text-rose-600 hover:bg-rose-100 dark:bg-rose-500/15 dark:text-rose-300"
                : "text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
            }`}
          >
            <SlidersHorizontal className="h-3.5 w-3.5" />
            {overlayVisible ? "关闭顶边条" : "体验顶边悬浮条"}
          </button>

          <button
            onClick={handleOpenShareModal}
            className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3.5 py-1.5 text-xs font-medium text-slate-700 shadow-2xs transition hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-100 dark:hover:bg-slate-700"
          >
            <Share2 className="h-3.5 w-3.5" />
            分享给其他电脑
          </button>
        </div>
      </footer>

      {/* Modal: Moonlight First-Time Setup */}
      {showRuntimeModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="w-full max-w-md rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
            <div className="mb-3 flex items-center justify-between">
              <h2 className="text-base font-semibold">首次准备超清连接引擎</h2>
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
              只需准备一次开源解码引擎（Moonlight Portable {runtimeStatus?.locked_version ?? "v6.2.0"}，约{" "}
              {runtimeStatus?.locked_size_mb ?? 35.5} MB），系统会自动进行官方 SHA256 完整性校验并配置为便携模式。
            </p>

            {/* Auto-detected local archive shortcut */}
            {runtimeStatus?.detected_local_archive && !installingRuntime && (
              <div className="mt-3.5 rounded-xl border border-emerald-200 bg-emerald-50/80 p-3 dark:border-emerald-500/30 dark:bg-emerald-500/10">
                <div className="text-xs font-medium text-emerald-800 dark:text-emerald-300">
                  发现本机已有官方安装包，可 1 秒离线完成！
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

            {/* Online download button */}
            {!installingRuntime ? (
              <div className="mt-3.5 space-y-3">
                <button
                  onClick={handleInstallOnline}
                  className="inline-flex w-full items-center justify-center gap-2 rounded-xl bg-blue-600 px-4 py-2.5 text-xs font-semibold text-white hover:bg-blue-500"
                >
                  <CloudDownload className="h-4 w-4" />
                  从官方源自动下载并校验安装
                </button>

                <div className="border-t border-slate-200 pt-3 dark:border-slate-800">
                  <label className="mb-1 block text-[11px] text-slate-500 dark:text-slate-400">
                    或粘贴手动下载的官方压缩包路径：
                  </label>
                  <div className="flex gap-2">
                    <input
                      value={localZipInput}
                      onChange={(e) => setLocalZipInput(e.target.value)}
                      placeholder="例如：D:\Downloads\MoonlightPortable-x64-6.2.0.zip"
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

      {/* Modal: Pairing 4-digit PIN */}
      {pairInfo && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
          <div className="w-full max-w-sm rounded-2xl border border-slate-200 bg-white p-5 text-center shadow-xl dark:border-slate-800 dark:bg-slate-900">
            <h2 className="text-base font-semibold">正在配对 {pairInfo.host}</h2>
            <p className="mt-1.5 text-xs text-slate-500 dark:text-slate-400">
              请在被控电脑的 Sunshine 界面输入下方 4 位配对码即可完成绑定：
            </p>
            <div className="my-4 rounded-2xl bg-slate-100 py-4 font-mono text-3xl font-bold tracking-[0.35em] text-blue-600 dark:bg-slate-800 dark:text-sky-400">
              {pairInfo.pin}
            </div>
            <button
              onClick={() => setPairInfo(null)}
              className="w-full rounded-xl bg-blue-600 py-2 text-xs font-semibold text-white hover:bg-blue-500"
            >
              已完成输入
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
              粘贴从被控电脑「分享给其他电脑」复制的配置内容，即可一键添加设备与最佳画质参数。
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
