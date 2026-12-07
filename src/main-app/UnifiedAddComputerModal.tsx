import { useEffect, useState } from "react";
import {
  AppWindow,
  CheckCircle2,
  Clock,
  Hash,
  Headphones,
  KeyRound,
  Maximize2,
  Monitor,
  Play,
  RefreshCw,
  Server,
  Sparkles,
  X,
} from "lucide-react";
import {
  claimRelayShortCode,
  connectWithTempInvite,
  importAndPairShareCode,
  parseInviteCode,
  saveRelaySettings,
  testRelayConnection,
} from "../shared/api";
import type {
  DeviceCard,
  HostSetupProgressEvent,
  ParsedInvitePreview,
  RelaySettings,
} from "../shared/types";

function extractEightDigits(raw: string): string | null {
  const trimmed = raw.trim();
  if (
    trimmed.includes("FD-SHARE:") ||
    trimmed.includes("FD-INVITE:") ||
    trimmed.startsWith("{") ||
    trimmed.includes(".")
  ) {
    return null;
  }
  const digits = trimmed.replace(/[^0-9]/g, "");
  return digits.length === 8 ? digits : null;
}

function formatCodeInput(raw: string): string {
  const trimmed = raw.trim();
  if (
    trimmed.includes("FD-SHARE:") ||
    trimmed.includes("FD-INVITE:") ||
    trimmed.startsWith("{") ||
    trimmed.includes(".") ||
    trimmed.length > 12
  ) {
    return raw;
  }
  const digits = raw.replace(/[^0-9]/g, "").slice(0, 8);
  return digits.length > 4 ? `${digits.slice(0, 4)}-${digits.slice(4)}` : digits;
}

function looksLikeIpv4(raw: string): boolean {
  const trimmed = raw.trim();
  return /^\d{1,3}(\.\d{1,3}){3}$/.test(trimmed);
}

function formatRemainingMinutes(expiresAtUnix: number): string {
  const diff = Math.max(0, expiresAtUnix - Math.floor(Date.now() / 1000));
  if (diff <= 0) return "已过期";
  if (diff < 60) return `剩余 ${diff} 秒`;
  const mins = Math.ceil(diff / 60);
  return `剩余约 ${mins} 分钟`;
}

export function UnifiedAddComputerModal({
  initialTab = "code",
  relaySettings,
  setupProgress,
  onRelayUpdated,
  onShareImported,
  onTempConnected,
  onManualSaved,
  onShowToast,
  onClose,
}: {
  initialTab?: "code" | "manual";
  relaySettings: RelaySettings;
  setupProgress: HostSetupProgressEvent | null;
  onRelayUpdated: (next: RelaySettings) => void;
  onShareImported: (message: string) => Promise<void> | void;
  onTempConnected: (message: string) => Promise<void> | void;
  onManualSaved: (card: DeviceCard) => Promise<void> | void;
  onShowToast: (text: string, isError?: boolean) => void;
  onClose: () => void;
}) {
  const [tab, setTab] = useState<"code" | "manual">(initialTab);

  // Unified code state (handles 8-digit share, 8-digit invite, FD-SHARE, FD-INVITE)
  const [codeInput, setCodeInput] = useState("");
  const [relayUrlDraft, setRelayUrlDraft] = useState(relaySettings.relay_url);
  const [editingRelay, setEditingRelay] = useState(!relaySettings.relay_url.trim());
  const [testingRelay, setTestingRelay] = useState(false);
  const [relayNote, setRelayNote] = useState<string | null>(null);

  const [busy, setBusy] = useState(false);
  const [busyStage, setBusyStage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Auto-routed temporary invite preview state (when 8-digit code or FD-INVITE resolves to a temp invite)
  const [resolvedInvitePayload, setResolvedInvitePayload] = useState<string | null>(null);
  const [invitePreview, setInvitePreview] = useState<ParsedInvitePreview | null>(null);
  const [tempPreferWindowed, setTempPreferWindowed] = useState(true);
  const [connectingTemp, setConnectingTemp] = useState(false);

  // Manual IP form state
  const [manualName, setManualName] = useState("");
  const [manualIp, setManualIp] = useState("");
  const [manualMaxHz, setManualMaxHz] = useState("120");
  const [manualPreferWindowed, setManualPreferWindowed] = useState(false);
  const [manualMac, setManualMac] = useState("");
  const [manualSubnetMask, setManualSubnetMask] = useState("");
  const [manualWolRelay, setManualWolRelay] = useState(false);

  useEffect(() => {
    setRelayUrlDraft(relaySettings.relay_url);
    setEditingRelay(!relaySettings.relay_url.trim());
  }, [relaySettings.relay_url]);

  const handleTestAndSaveRelay = async () => {
    const url = relayUrlDraft.trim();
    if (!url) {
      setError("请先填写盲信箱地址（如 https://relay.finedesk.cc）");
      return;
    }
    setError(null);
    setRelayNote(null);
    setTestingRelay(true);
    try {
      const health = await testRelayConnection(url);
      if (!health.reachable) {
        setError(health.detail);
        return;
      }
      const saved = await saveRelaySettings(health.relay_url, null);
      setRelayUrlDraft(saved.relay_url);
      setEditingRelay(false);
      setRelayNote(`✓ ${health.detail}`);
      onRelayUpdated(saved);
      onShowToast(`盲信箱已连通并保存（${health.latency_ms}ms）`);
    } catch (err) {
      setError(String(err));
    } finally {
      setTestingRelay(false);
    }
  };

  const handleResolveAndAdd = async () => {
    const trimmed = codeInput.trim();
    if (!trimmed) {
      setError("请输入对方显示的 8 位数字连接码（也支持直接粘贴离线长码）");
      return;
    }

    // Friendly assist: if user typed a bare IPv4 address into the code box, jump to Manual IP tab pre-filled!
    if (looksLikeIpv4(trimmed)) {
      setManualIp(trimmed);
      setTab("manual");
      setError(null);
      onShowToast("已识别为 IP 地址，为你切换到「手动填 IP」");
      return;
    }

    setError(null);
    setBusy(true);

    try {
      // Case 1: Offline temporary invite long code
      if (trimmed.includes("FD-INVITE:")) {
        setBusyStage("正在解析临时邀请并探测局域网 / 跨网线路...");
        const preview = await parseInviteCode(trimmed);
        setResolvedInvitePayload(trimmed);
        setInvitePreview(preview);
        return;
      }

      // Case 2: Offline permanent share long code / JSON bundle
      if (trimmed.includes("FD-SHARE:") || trimmed.startsWith("{")) {
        setBusyStage("正在解析专属连接码并自动入网配对...");
        const res = await importAndPairShareCode(trimmed, null);
        await onShareImported(res.message);
        onClose();
        return;
      }

      // Case 3: Universal 8-digit short code (auto-routes both Permanent Share & Temporary Invite without wasting burn-after-read slot!)
      const eightDigits = extractEightDigits(trimmed);
      if (!eightDigits) {
        setError("请输入完整的 8 位数字码（例如 4829-7316），或粘贴 FD-SHARE / FD-INVITE 离线长码。");
        return;
      }

      const effectiveRelay = relayUrlDraft.trim() || relaySettings.relay_url.trim();
      if (!effectiveRelay) {
        setError("使用 8 位数字码前，请先在下方填写与对方一致的盲信箱地址。");
        setEditingRelay(true);
        return;
      }

      if (effectiveRelay !== relaySettings.relay_url) {
        const saved = await saveRelaySettings(effectiveRelay, null).catch(() => null);
        if (saved) onRelayUpdated(saved);
      }

      setBusyStage("正在从零知识盲信箱解密 8 位数字码...");
      const claimed = await claimRelayShortCode(eightDigits, effectiveRelay);

      if (claimed.kind === "invite") {
        setBusyStage("已识别为「临时远程协助」，正在探测最优直连线路...");
        const preview = await parseInviteCode(claimed.payload);
        setResolvedInvitePayload(claimed.payload);
        setInvitePreview(preview);
        onShowToast("已自动识别为临时远程协助，核对主机名后一键连接即可");
        return;
      }

      // Permanent exclusive share code -> auto-join WAN (if needed) + add card + save DPAPI password + silent pair + auto-enable local host mutual trust
      setBusyStage("已识别为「长期专属设备」，正在自动配对并开启本机双向互信...");
      const res = await importAndPairShareCode(claimed.payload, null);
      await onShareImported(res.message);
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
      setBusyStage(null);
    }
  };

  const handleConnectResolvedTemp = async () => {
    if (!resolvedInvitePayload) return;
    setError(null);
    setConnectingTemp(true);
    try {
      const cfg = await connectWithTempInvite(resolvedInvitePayload, tempPreferWindowed);
      await onTempConnected(
        `已进入临时远程画面（断开即失效） · ${cfg.width}×${cfg.height} @ ${cfg.fps}Hz`,
      );
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setConnectingTemp(false);
    }
  };

  const handleSaveManual = async () => {
    const ip = manualIp.trim();
    const name = manualName.trim() || ip;
    if (!ip) {
      setError("请填写目标电脑的局域网或跨网 IP 地址");
      return;
    }
    const hz = Math.min(240, Math.max(60, Number(manualMaxHz) || 120));
    const card: DeviceCard = {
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
      prefer_windowed: manualPreferWindowed,
      mac_address: manualMac.trim() || null,
      lan_ip: ip,
      subnet_mask: manualSubnetMask.trim() || null,
      wol_relay_enabled: manualWolRelay,
    };
    await onManualSaved(card);
    onClose();
  };

  const isLongCode =
    codeInput.includes("FD-SHARE:") ||
    codeInput.includes("FD-INVITE:") ||
    codeInput.trim().startsWith("{");

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4 backdrop-blur-xs">
      <div className="w-full max-w-md rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
        {/* Header */}
        <div className="mb-3.5 flex items-center justify-between">
          <div className="flex items-center gap-2">
            <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-blue-50 text-blue-600 dark:bg-blue-500/15 dark:text-blue-400">
              {invitePreview ? <Headphones className="h-4 w-4" /> : <Monitor className="h-4 w-4" />}
            </div>
            <div>
              <h2 className="text-base font-semibold text-slate-900 dark:text-white">
                {invitePreview ? "已识别临时远程协助" : "添加电脑"}
              </h2>
              <p className="text-[11px] text-slate-500 dark:text-slate-400">
                {invitePreview
                  ? "本次连接断开后自动失效解绑，不写入常驻设备列表"
                  : "输入 8 位码自动识别长期 / 临时、局域网 / 跨外网"}
              </p>
            </div>
          </div>
          <button
            disabled={busy || connectingTemp}
            onClick={onClose}
            className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 disabled:opacity-40 dark:hover:bg-slate-800"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Resolved Temporary Invite View (Zero-waste auto-routing!) */}
        {invitePreview ? (
          <div className="space-y-3.5">
            <div className="rounded-2xl border border-indigo-200/90 bg-indigo-50/55 p-4 text-xs dark:border-indigo-500/30 dark:bg-indigo-500/10">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <CheckCircle2 className="h-4 w-4 shrink-0 text-indigo-600 dark:text-indigo-400" />
                  <span className="text-sm font-semibold text-slate-900 dark:text-white">
                    {invitePreview.host_name}
                  </span>
                </div>
                <span
                  className={`rounded-full px-2.5 py-0.5 text-[11px] font-medium ${
                    invitePreview.is_expired
                      ? "bg-rose-100 text-rose-700 dark:bg-rose-500/20 dark:text-rose-300"
                      : invitePreview.best_ip
                        ? "bg-emerald-100 text-emerald-700 dark:bg-emerald-500/20 dark:text-emerald-300"
                        : "bg-amber-100 text-amber-700 dark:bg-amber-500/20 dark:text-amber-300"
                  }`}
                >
                  {invitePreview.is_expired
                    ? "邀请码已过期"
                    : invitePreview.best_ip
                      ? invitePreview.best_connection_kind === "lan_direct"
                        ? `局域网直连 (${invitePreview.best_ip})`
                        : `跨网直连 (${invitePreview.best_ip})`
                      : invitePreview.has_tailscale_auth_key
                        ? "跨网自动入网就绪"
                        : "暂未连通"}
                </span>
              </div>

              <div className="mt-2 flex items-center justify-between text-[11px] text-slate-500 dark:text-slate-400">
                <span className="truncate font-mono">{invitePreview.candidate_ips.join(" · ")}</span>
                <span className="inline-flex shrink-0 items-center gap-1">
                  <Clock className="h-3 w-3" />
                  {formatRemainingMinutes(invitePreview.expires_at_unix)}
                </span>
              </div>

              {invitePreview.needs_tailscale_join && !invitePreview.is_expired && (
                <div className="mt-2.5 rounded-xl border border-blue-200 bg-white/90 px-3 py-2 text-[11px] text-blue-800 dark:border-blue-500/30 dark:bg-slate-900/70 dark:text-blue-200">
                  {invitePreview.has_tailscale_auth_key ? (
                    <span className="inline-flex items-center gap-1.5">
                      <KeyRound className="h-3.5 w-3.5 shrink-0 text-blue-600" />
                      已附带跨网入网密钥，点击下方按钮将自动免密入网并直连。
                    </span>
                  ) : (
                    <span>对方不在当前局域网且未附带跨网密钥，请确认双方在同一局域网或已接入跨外网。</span>
                  )}
                </div>
              )}
            </div>

            <div className="flex items-center justify-between rounded-xl border border-slate-200/80 bg-slate-50/70 px-3.5 py-2 text-xs dark:border-slate-800 dark:bg-slate-800/60">
              <span className="text-slate-600 dark:text-slate-300">临时画面显示模式</span>
              <div className="flex rounded-lg bg-slate-200/70 p-0.5 text-[11px] dark:bg-slate-900">
                <button
                  type="button"
                  onClick={() => setTempPreferWindowed(true)}
                  className={`rounded-md px-2.5 py-1 font-medium transition ${
                    tempPreferWindowed
                      ? "bg-white text-blue-700 shadow-2xs dark:bg-slate-700 dark:text-sky-300"
                      : "text-slate-500"
                  }`}
                >
                  窗口（推荐）
                </button>
                <button
                  type="button"
                  onClick={() => setTempPreferWindowed(false)}
                  className={`rounded-md px-2.5 py-1 font-medium transition ${
                    !tempPreferWindowed
                      ? "bg-white text-slate-900 shadow-2xs dark:bg-slate-700 dark:text-white"
                      : "text-slate-500"
                  }`}
                >
                  1:1 全屏
                </button>
              </div>
            </div>

            {connectingTemp && setupProgress && (
              <div className="space-y-1 rounded-xl bg-blue-50/80 p-3 dark:bg-blue-500/15">
                <div className="flex justify-between text-[11px] font-medium text-blue-700 dark:text-sky-300">
                  <span>{setupProgress.message}</span>
                  <span>{setupProgress.percent}%</span>
                </div>
                <div className="h-1.5 w-full overflow-hidden rounded-full bg-blue-200/70 dark:bg-slate-700">
                  <div
                    className="h-full rounded-full bg-blue-600 transition-all"
                    style={{ width: `${setupProgress.percent}%` }}
                  />
                </div>
              </div>
            )}

            {error && <p className="whitespace-pre-wrap text-xs text-rose-500">{error}</p>}

            <div className="flex items-center justify-between gap-2 pt-1">
              <button
                type="button"
                disabled={connectingTemp}
                onClick={() => {
                  setInvitePreview(null);
                  setResolvedInvitePayload(null);
                  setCodeInput("");
                  setError(null);
                }}
                className="rounded-xl px-3 py-2 text-xs font-medium text-slate-500 hover:bg-slate-100 disabled:opacity-40 dark:text-slate-400 dark:hover:bg-slate-800"
              >
                返回重输
              </button>
              <button
                type="button"
                disabled={
                  connectingTemp ||
                  invitePreview.is_expired ||
                  (!invitePreview.best_ip && !invitePreview.has_tailscale_auth_key)
                }
                onClick={() => void handleConnectResolvedTemp()}
                className="inline-flex items-center gap-1.5 rounded-xl bg-indigo-600 px-4 py-2 text-xs font-semibold text-white shadow-2xs transition hover:bg-indigo-500 disabled:opacity-50"
              >
                {connectingTemp ? (
                  <RefreshCw className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Play className="h-3.5 w-3.5 fill-current" />
                )}
                {connectingTemp ? "正在免密连接..." : "一键临时连接"}
              </button>
            </div>
          </div>
        ) : (
          <>
            {/* Mode Switcher: Universal 8-Digit Code (Default) vs Manual LAN IP */}
            <div className="mb-3.5 flex rounded-xl bg-slate-100 p-1 text-xs dark:bg-slate-800">
              <button
                type="button"
                disabled={busy}
                onClick={() => {
                  setTab("code");
                  setError(null);
                }}
                className={`flex flex-1 items-center justify-center gap-1.5 rounded-lg py-1.5 font-semibold transition ${
                  tab === "code"
                    ? "bg-white text-blue-700 shadow-2xs dark:bg-slate-700 dark:text-sky-300"
                    : "text-slate-500 dark:text-slate-400"
                }`}
              >
                <Hash className="h-3.5 w-3.5" />8 位连接码（推荐）
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => {
                  setTab("manual");
                  setError(null);
                }}
                className={`flex flex-1 items-center justify-center gap-1.5 rounded-lg py-1.5 font-semibold transition ${
                  tab === "manual"
                    ? "bg-white text-slate-900 shadow-2xs dark:bg-slate-700 dark:text-white"
                    : "text-slate-500 dark:text-slate-400"
                }`}
              >
                <Monitor className="h-3.5 w-3.5" />
                手动填 IP
              </button>
            </div>

            {tab === "code" ? (
              <div className="space-y-3">
                <p className="text-xs leading-relaxed text-slate-500 dark:text-slate-400">
                  输入对方电脑显示的 <strong>8 位数字码</strong>（或直接粘贴离线长码），系统自动区分<strong>长期专属绑定</strong>与<strong>临时协助</strong>并完成免密配对。
                </p>

                {isLongCode ? (
                  <textarea
                    autoFocus
                    rows={3}
                    disabled={busy}
                    value={codeInput}
                    onChange={(e) => setCodeInput(e.target.value)}
                    placeholder="已识别为离线长码（FD-SHARE:... 或 FD-INVITE:...）"
                    className="w-full rounded-xl border border-blue-300 bg-slate-50 p-3 font-mono text-xs outline-none focus:border-blue-500 focus:bg-white dark:border-blue-500/50 dark:bg-slate-800 dark:focus:bg-slate-900"
                  />
                ) : (
                  <input
                    autoFocus
                    disabled={busy}
                    value={codeInput}
                    onChange={(e) => setCodeInput(formatCodeInput(e.target.value))}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && !busy) void handleResolveAndAdd();
                    }}
                    placeholder="4829-7316"
                    className="w-full rounded-xl border border-slate-200 bg-slate-50 px-4 py-3.5 text-center font-mono text-2xl font-bold tracking-[0.24em] text-slate-900 outline-none placeholder:text-slate-300 focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:text-white dark:placeholder:text-slate-600 dark:focus:bg-slate-900"
                  />
                )}

                {/* Compact Blind Mailbox status / override */}
                {!isLongCode && (
                  <div className="rounded-xl border border-slate-200/80 bg-slate-50/75 px-3 py-2 text-[11px] dark:border-slate-800 dark:bg-slate-800/50">
                    {!editingRelay && relayUrlDraft.trim() ? (
                      <div className="flex items-center justify-between gap-2 text-slate-600 dark:text-slate-300">
                        <span className="inline-flex min-w-0 items-center gap-1.5 truncate">
                          <Server className="h-3.5 w-3.5 shrink-0 text-emerald-500" />
                          <span className="truncate font-mono">盲信箱：{relayUrlDraft}</span>
                        </span>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => setEditingRelay(true)}
                          className="shrink-0 font-medium text-blue-600 hover:underline dark:text-sky-400"
                        >
                          修改
                        </button>
                      </div>
                    ) : (
                      <div className="space-y-1.5">
                        <div className="flex items-center justify-between text-slate-600 dark:text-slate-300">
                          <span className="font-medium">盲信箱地址（需与对方一致）</span>
                          {relayUrlDraft.trim() && (
                            <button
                              type="button"
                              onClick={() => setEditingRelay(false)}
                              className="text-slate-400 hover:text-slate-600"
                            >
                              收起
                            </button>
                          )}
                        </div>
                        <div className="flex gap-1.5">
                          <input
                            disabled={busy || testingRelay}
                            value={relayUrlDraft}
                            onChange={(e) => setRelayUrlDraft(e.target.value)}
                            placeholder="https://relay.finedesk.cc"
                            className="min-w-0 flex-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 font-mono text-[11px] outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-900"
                          />
                          <button
                            type="button"
                            disabled={busy || testingRelay}
                            onClick={() => void handleTestAndSaveRelay()}
                            className="shrink-0 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
                          >
                            {testingRelay ? "测试中..." : "测试并保存"}
                          </button>
                        </div>
                      </div>
                    )}
                    {relayNote && (
                      <div className="mt-1 text-[11px] text-emerald-600 dark:text-emerald-400">
                        {relayNote}
                      </div>
                    )}
                  </div>
                )}

                {busy && (
                  <div className="space-y-1 rounded-xl bg-blue-50/80 p-3 dark:bg-blue-500/15">
                    <div className="flex justify-between text-[11px] font-medium text-blue-700 dark:text-sky-300">
                      <span>{setupProgress?.message ?? busyStage ?? "正在处理..."}</span>
                      {setupProgress && <span>{setupProgress.percent}%</span>}
                    </div>
                    <div className="h-1.5 w-full overflow-hidden rounded-full bg-blue-200/70 dark:bg-slate-700">
                      <div
                        className="h-full rounded-full bg-blue-600 transition-all"
                        style={{ width: `${setupProgress?.percent ?? 35}%` }}
                      />
                    </div>
                  </div>
                )}

                {error && <p className="whitespace-pre-wrap text-xs text-rose-500">{error}</p>}

                <div className="flex items-center justify-between pt-1">
                  <span className="text-[11px] text-slate-400">
                    支持 8 位短码 / 离线长码直接粘贴
                  </span>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      disabled={busy}
                      onClick={onClose}
                      className="rounded-xl px-3.5 py-2 text-xs font-medium text-slate-600 hover:bg-slate-100 disabled:opacity-40 dark:text-slate-300 dark:hover:bg-slate-800"
                    >
                      取消
                    </button>
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void handleResolveAndAdd()}
                      className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500 disabled:opacity-60"
                    >
                      {busy ? (
                        <RefreshCw className="h-3.5 w-3.5 animate-spin" />
                      ) : (
                        <Sparkles className="h-3.5 w-3.5" />
                      )}
                      {busy ? "正在识别并配置..." : "自动识别并添加"}
                    </button>
                  </div>
                </div>
              </div>
            ) : (
              /* Tab 2: Manual IP (LAN / Advanced) */
              <div className="space-y-3 text-xs">
                <div>
                  <label className="mb-1 block font-medium text-slate-600 dark:text-slate-300">
                    电脑名称
                  </label>
                  <input
                    value={manualName}
                    onChange={(e) => setManualName(e.target.value)}
                    placeholder="例如：办公室台式机"
                    className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 text-sm outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                  />
                </div>
                <div>
                  <label className="mb-1 block font-medium text-slate-600 dark:text-slate-300">
                    电脑 IP 地址（局域网 IP 或跨网加密 IP）
                  </label>
                  <input
                    autoFocus
                    value={manualIp}
                    onChange={(e) => setManualIp(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") void handleSaveManual();
                    }}
                    placeholder="例如：192.168.1.100 或 100.64.0.10"
                    className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 font-mono text-sm outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                  />
                </div>
                <div>
                  <label className="mb-1 block font-medium text-slate-600 dark:text-slate-300">
                    对方显示器最高刷新率（Hz，默认 120）
                  </label>
                  <input
                    value={manualMaxHz}
                    onChange={(e) => setManualMaxHz(e.target.value)}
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
                      onClick={() => setManualPreferWindowed(false)}
                      className={`inline-flex items-center justify-center gap-1.5 rounded-xl border px-3 py-2 text-xs font-medium transition ${
                        !manualPreferWindowed
                          ? "border-blue-500 bg-blue-50 text-blue-700 dark:border-blue-500/60 dark:bg-blue-500/15 dark:text-sky-300"
                          : "border-slate-200 bg-slate-50 text-slate-600 hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300"
                      }`}
                    >
                      <Maximize2 className="h-3.5 w-3.5" />
                      1:1 全屏（推荐）
                    </button>
                    <button
                      type="button"
                      onClick={() => setManualPreferWindowed(true)}
                      className={`inline-flex items-center justify-center gap-1.5 rounded-xl border px-3 py-2 text-xs font-medium transition ${
                        manualPreferWindowed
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
                      value={manualMac}
                      onChange={(e) => setManualMac(e.target.value)}
                      placeholder="AA:BB:CC:DD:EE:FF"
                      className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 font-mono text-xs outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block font-medium text-slate-600 dark:text-slate-300">
                      子网掩码 / 前缀（可选）
                    </label>
                    <input
                      value={manualSubnetMask}
                      onChange={(e) => setManualSubnetMask(e.target.value)}
                      placeholder="255.255.255.0 或 24"
                      className="w-full rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 font-mono text-xs outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
                    />
                  </div>
                </div>
                <label className="flex cursor-pointer items-center gap-2 rounded-xl border border-slate-200/80 bg-slate-50/70 px-3 py-2 text-[11px] text-slate-600 dark:border-slate-800 dark:bg-slate-800/60 dark:text-slate-300">
                  <input
                    type="checkbox"
                    checked={manualWolRelay}
                    onChange={(e) => setManualWolRelay(e.target.checked)}
                    className="rounded border-slate-300 text-blue-600"
                  />
                  <span>离线时启用跨网盲信箱代唤醒（需配置 WoL 通道）</span>
                </label>

                {error && <p className="text-xs text-rose-500">{error}</p>}

                <div className="flex justify-end gap-2 pt-2">
                  <button
                    type="button"
                    onClick={onClose}
                    className="rounded-xl px-4 py-2 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
                  >
                    取消
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleSaveManual()}
                    className="rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-500"
                  >
                    保存电脑
                  </button>
                </div>
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}
