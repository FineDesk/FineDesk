import { useEffect, useState } from "react";
import {
  Check,
  Clock,
  Copy,
  ExternalLink,
  Globe,
  Headphones,
  KeyRound,
  Link2,
  Play,
  RefreshCw,
  ShieldCheck,
  Trash2,
  UserPlus,
  Wifi,
  X,
} from "lucide-react";
import {
  connectWithTempInvite,
  createTempInvite,
  joinTailscaleFromInvite,
  openExternalUrl,
  parseInviteCode,
  revokeTempInvite,
} from "../shared/api";
import type {
  HostSetupProgressEvent,
  ParsedInvitePreview,
  TempInviteView,
} from "../shared/types";

function formatRemainingMinutes(expiresAtUnix: number): string {
  const nowSec = Math.floor(Date.now() / 1000);
  const diff = expiresAtUnix - nowSec;
  if (diff <= 0) return "已过期";
  const mins = Math.ceil(diff / 60);
  return `剩余约 ${mins} 分钟`;
}

function formatUnixClock(ts: number): string {
  try {
    const d = new Date(ts * 1000);
    return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  } catch {
    return "--:--";
  }
}

export function HostInviteModal({
  activeInvite,
  hostFullyReady,
  tailscaleOnline,
  onInviteUpdated,
  onOpenHostEnable,
  onShowToast,
  onClose,
}: {
  activeInvite: TempInviteView | null;
  hostFullyReady: boolean;
  tailscaleOnline: boolean;
  onInviteUpdated: (inv: TempInviteView | null) => void;
  onOpenHostEnable: () => void;
  onShowToast: (text: string, isError?: boolean) => void;
  onClose: () => void;
}) {
  const [ttlMinutes, setTtlMinutes] = useState<number>(30);
  const [autoRevoke, setAutoRevoke] = useState<boolean>(true);
  const [showCrossNetKey, setShowCrossNetKey] = useState<boolean>(false);
  const [authKeyInput, setAuthKeyInput] = useState<string>("");
  const [creating, setCreating] = useState<boolean>(false);
  const [revoking, setRevoking] = useState<boolean>(false);
  const [copiedMode, setCopiedMode] = useState<"text" | "code" | null>(null);
  const [error, setError] = useState<string | null>(null);

  const handleGenerate = async () => {
    setError(null);
    setCreating(true);
    try {
      const inv = await createTempInvite({
        ttlMinutes,
        autoRevokeOnDisconnect: autoRevoke,
        tailscaleAuthKey: authKeyInput.trim() ? authKeyInput.trim() : null,
      });
      onInviteUpdated(inv);
      onShowToast("临时协助邀请码已生成，可一键复制发给对方");
    } catch (err) {
      setError(String(err));
    } finally {
      setCreating(false);
    }
  };

  const handleRevoke = async () => {
    setError(null);
    setRevoking(true);
    try {
      await revokeTempInvite();
      onInviteUpdated(null);
      onShowToast("已撤销临时邀请并清理访客临时权限");
    } catch (err) {
      setError(String(err));
    } finally {
      setRevoking(false);
    }
  };

  const handleCopy = async (content: string, mode: "text" | "code") => {
    await navigator.clipboard.writeText(content);
    setCopiedMode(mode);
    setTimeout(() => setCopiedMode(null), 2000);
    onShowToast(mode === "text" ? "已复制完整邀请文案，直接粘贴发给对方即可" : "已复制临时邀请码");
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
      <div className="w-full max-w-lg rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
        <div className="mb-3 flex items-center justify-between">
          <div className="flex items-center gap-2">
            <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-blue-50 text-blue-600 dark:bg-blue-500/15 dark:text-blue-400">
              <UserPlus className="h-4 w-4" />
            </div>
            <div>
              <h2 className="text-base font-semibold text-slate-900 dark:text-white">
                邀请他人临时控制本机
              </h2>
              <p className="text-[11px] text-slate-500 dark:text-slate-400">
                独立临时密码，不泄露本机固定密码；断开后自动销毁并解绑访客证书
              </p>
            </div>
          </div>
          <button
            onClick={onClose}
            className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {!hostFullyReady ? (
          <div className="rounded-xl border border-amber-200 bg-amber-50/90 p-4 text-xs text-amber-800 dark:border-amber-500/30 dark:bg-amber-500/10 dark:text-amber-200">
            <p className="font-semibold">本机尚未完成被控授权准备</p>
            <p className="mt-1 leading-relaxed opacity-90">
              请先点击下方按钮完成一键开启允许被控（约 10–20 秒），即可随时生成临时协助邀请码。
            </p>
            <button
              onClick={() => {
                onClose();
                onOpenHostEnable();
              }}
              className="mt-3 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-500"
            >
              去开启允许被控
            </button>
          </div>
        ) : activeInvite ? (
          <div className="space-y-3.5">
            {/* Active invite status card */}
            <div className="rounded-2xl border border-blue-200/90 bg-blue-50/70 p-4 dark:border-blue-500/30 dark:bg-blue-500/10">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <span
                    className={`h-2 w-2 rounded-full ${
                      activeInvite.status === "waiting"
                        ? "animate-pulse bg-blue-500"
                        : "animate-pulse bg-emerald-500"
                    }`}
                  />
                  <span className="text-xs font-semibold text-slate-900 dark:text-white">
                    {activeInvite.status === "waiting"
                      ? "等待协助方粘贴邀请码连接..."
                      : `已由「${activeInvite.guest_name ?? activeInvite.guest_ip ?? "协助方"}」接入协助中`}
                  </span>
                </div>
                <span className="inline-flex items-center gap-1 rounded-full bg-white/90 px-2.5 py-0.5 text-[11px] font-medium text-slate-600 dark:bg-slate-800 dark:text-slate-300">
                  <Clock className="h-3 w-3 text-blue-500" />
                  有效至 {formatUnixClock(activeInvite.expires_at_unix)}（
                  {formatRemainingMinutes(activeInvite.expires_at_unix)}）
                </span>
              </div>

              <div className="mt-3 flex items-center justify-between rounded-xl border border-blue-200/70 bg-white px-3.5 py-2.5 dark:border-slate-700 dark:bg-slate-900/90">
                <div>
                  <div className="text-[11px] text-slate-400">本次独立临时密码</div>
                  <div className="mt-0.5 font-mono text-2xl font-bold tracking-[0.22em] text-slate-900 dark:text-white">
                    {activeInvite.temp_password}
                  </div>
                </div>
                <div className="text-right text-[11px] text-slate-500 dark:text-slate-400">
                  <div>可连地址</div>
                  <div className="mt-0.5 font-mono text-slate-700 dark:text-slate-200">
                    {activeInvite.candidate_ips.join(" · ")}
                  </div>
                </div>
              </div>

              <div className="mt-2.5 flex flex-wrap items-center gap-2 text-[11px] text-slate-600 dark:text-slate-300">
                <span className="inline-flex items-center gap-1 rounded-full bg-emerald-50 px-2 py-0.5 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                  <ShieldCheck className="h-3 w-3" />
                  {activeInvite.auto_revoke_on_disconnect
                    ? "断开后自动销毁并解绑对方证书"
                    : "需手动撤销或到期失效"}
                </span>
                {activeInvite.includes_tailscale_auth_key && (
                  <span className="inline-flex items-center gap-1 rounded-full bg-indigo-50 px-2 py-0.5 text-indigo-700 dark:bg-indigo-500/15 dark:text-indigo-300">
                    <Globe className="h-3 w-3" />
                    已附带跨网一键入网密钥
                  </span>
                )}
              </div>
            </div>

            {/* Copyable single-line invite text */}
            <div>
              <label className="mb-1 block text-xs font-medium text-slate-600 dark:text-slate-300">
                发给对方的邀请内容（微信/QQ 整段粘贴即可，对方无需手输 IP 与密码）
              </label>
              <textarea
                readOnly
                rows={4}
                value={activeInvite.share_text}
                className="w-full rounded-xl border border-slate-200 bg-slate-50 p-3 font-mono text-[11px] leading-relaxed text-slate-700 outline-none dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
              />
            </div>

            {error && <p className="text-xs text-rose-500">{error}</p>}

            <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
              <button
                disabled={revoking}
                onClick={() => void handleRevoke()}
                className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-3.5 py-2 text-xs font-semibold text-white shadow-2xs transition hover:bg-rose-500 disabled:opacity-60"
              >
                <Trash2 className="h-3.5 w-3.5" />
                {revoking ? "撤销中..." : "立即撤销邀请"}
              </button>

              <div className="flex items-center gap-2">
                <button
                  onClick={() => void handleCopy(activeInvite.invite_code, "code")}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
                >
                  {copiedMode === "code" ? (
                    <Check className="h-3.5 w-3.5 text-emerald-500" />
                  ) : (
                    <Link2 className="h-3.5 w-3.5" />
                  )}
                  仅复制邀请码
                </button>
                <button
                  onClick={() => void handleCopy(activeInvite.share_text, "text")}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500"
                >
                  {copiedMode === "text" ? (
                    <Check className="h-3.5 w-3.5" />
                  ) : (
                    <Copy className="h-3.5 w-3.5" />
                  )}
                  {copiedMode === "text" ? "已复制" : "一键复制发给对方"}
                </button>
              </div>
            </div>
          </div>
        ) : (
          <div className="space-y-4">
            {/* TTL selector */}
            <div>
              <label className="mb-1.5 block text-xs font-medium text-slate-700 dark:text-slate-300">
                邀请码有效期
              </label>
              <div className="grid grid-cols-3 gap-2">
                {[15, 30, 60].map((m) => (
                  <button
                    key={m}
                    onClick={() => setTtlMinutes(m)}
                    className={`rounded-xl border px-3 py-2 text-xs font-semibold transition ${
                      ttlMinutes === m
                        ? "border-blue-500 bg-blue-50 text-blue-700 dark:border-blue-400 dark:bg-blue-500/20 dark:text-sky-300"
                        : "border-slate-200 bg-white text-slate-600 hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300"
                    }`}
                  >
                    {m} 分钟
                  </button>
                ))}
              </div>
            </div>

            {/* Auto-revoke toggle */}
            <label className="flex cursor-pointer items-start gap-2.5 rounded-xl border border-slate-200/90 bg-slate-50/70 px-3.5 py-2.5 dark:border-slate-800 dark:bg-slate-800/60">
              <input
                type="checkbox"
                checked={autoRevoke}
                onChange={(e) => setAutoRevoke(e.target.checked)}
                className="mt-0.5 rounded border-slate-300 text-blue-600"
              />
              <div className="text-xs">
                <div className="font-semibold text-slate-800 dark:text-slate-100">
                  对方断开后自动焚毁并解绑访客证书（推荐）
                </div>
                <div className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
                  协助结束即自动失效，对方无法再次静默连入，也不会影响你自己的常用设备
                </div>
              </div>
            </label>

            {/* Optional cross-internet AuthKey attachment */}
            <div className="rounded-xl border border-slate-200/80 bg-white p-3 dark:border-slate-800 dark:bg-slate-900/60">
              <button
                type="button"
                onClick={() => setShowCrossNetKey((v) => !v)}
                className="flex w-full items-center justify-between text-xs font-medium text-slate-700 dark:text-slate-200"
              >
                <span className="inline-flex items-center gap-1.5">
                  <Globe className="h-3.5 w-3.5 text-blue-500" />
                  跨外网协助选项（可选：附带临时组网密钥）
                </span>
                <span className="text-[11px] text-blue-600 dark:text-sky-400">
                  {showCrossNetKey ? "收起" : "展开"}
                </span>
              </button>
              {showCrossNetKey && (
                <div className="mt-2.5 space-y-2">
                  <p className="text-[11px] leading-relaxed text-slate-500 dark:text-slate-400">
                    {tailscaleOnline
                      ? "本机已连入跨网私网。若协助方电脑不在同一局域网且尚未加入你的组网，可粘贴一条 Ephemeral 一次性 AuthKey，对方点一下即可免浏览器自动入网并连接。"
                      : "提示：本机当前仅在局域网模式。若需邀请外网电脑协助，建议先在「跨外网组网中心」加入私网。"}
                  </p>
                  <div className="flex gap-2">
                    <input
                      type="password"
                      value={authKeyInput}
                      onChange={(e) => setAuthKeyInput(e.target.value)}
                      placeholder="可选填 tskey-auth-...（留空仅局域网或同私网可用）"
                      className="min-w-0 flex-1 rounded-xl border border-slate-200 bg-slate-50 px-3 py-1.5 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
                    />
                    <button
                      type="button"
                      onClick={() =>
                        void openExternalUrl("https://login.tailscale.com/admin/settings/keys")
                      }
                      className="inline-flex shrink-0 items-center gap-1 rounded-xl border border-slate-200 px-2.5 py-1.5 text-[11px] font-medium text-slate-600 hover:bg-slate-50 dark:border-slate-700 dark:text-slate-300"
                    >
                      <ExternalLink className="h-3 w-3" />
                      去生成
                    </button>
                  </div>
                </div>
              )}
            </div>

            {error && <p className="text-xs text-rose-500">{error}</p>}

            <div className="flex justify-end gap-2 pt-1">
              <button
                onClick={onClose}
                className="rounded-xl px-4 py-2 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
              >
                取消
              </button>
              <button
                disabled={creating}
                onClick={() => void handleGenerate()}
                className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500 disabled:opacity-60"
              >
                {creating ? (
                  <RefreshCw className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <UserPlus className="h-3.5 w-3.5" />
                )}
                {creating ? "生成中..." : "生成临时协助邀请码"}
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

export function AssistOtherModal({
  setupProgress,
  onOpenWanWizard,
  onConnected,
  onShowToast,
  onClose,
}: {
  setupProgress: HostSetupProgressEvent | null;
  onOpenWanWizard: () => void;
  onConnected: () => void;
  onShowToast: (text: string, isError?: boolean) => void;
  onClose: () => void;
}) {
  const [rawText, setRawText] = useState("");
  const [probing, setProbing] = useState(false);
  const [preview, setPreview] = useState<ParsedInvitePreview | null>(null);
  const [preferWindowed, setPreferWindowed] = useState(true);
  const [joiningWan, setJoiningWan] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const probeText = async (text: string) => {
    const trimmed = text.trim();
    if (!trimmed) {
      setPreview(null);
      setError(null);
      return;
    }
    setProbing(true);
    setError(null);
    try {
      const p = await parseInviteCode(trimmed);
      setPreview(p);
    } catch (err) {
      setPreview(null);
      setError(String(err));
    } finally {
      setProbing(false);
    }
  };

  useEffect(() => {
    const trimmed = rawText.trim();
    if (!trimmed) {
      setPreview(null);
      setError(null);
      return;
    }
    const timer = window.setTimeout(() => {
      void probeText(trimmed);
    }, 350);
    return () => window.clearTimeout(timer);
  }, [rawText]);

  const handleJoinFromInvite = async () => {
    setError(null);
    setJoiningWan(true);
    try {
      await joinTailscaleFromInvite(rawText);
      onShowToast("已自动加入跨网安全私网，正在重新探测对方电脑...");
      await probeText(rawText);
    } catch (err) {
      setError(String(err));
    } finally {
      setJoiningWan(false);
    }
  };

  const handleConnect = async () => {
    setError(null);
    setConnecting(true);
    try {
      const cfg = await connectWithTempInvite(rawText, preferWindowed);
      onShowToast(`已进入临时协助画面 · ${cfg.width}×${cfg.height} @ ${cfg.fps}Hz`);
      onConnected();
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setConnecting(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
      <div className="w-full max-w-lg rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
        <div className="mb-3 flex items-center justify-between">
          <div className="flex items-center gap-2">
            <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-indigo-50 text-indigo-600 dark:bg-indigo-500/15 dark:text-indigo-400">
              <Headphones className="h-4 w-4" />
            </div>
            <div>
              <h2 className="text-base font-semibold text-slate-900 dark:text-white">
                协助他人（粘贴临时邀请码）
              </h2>
              <p className="text-[11px] text-slate-500 dark:text-slate-400">
                自动识别局域网或跨网最快线路，本次协助不保存对方设备与密码
              </p>
            </div>
          </div>
          <button
            onClick={onClose}
            className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <textarea
          rows={4}
          value={rawText}
          onChange={(e) => setRawText(e.target.value)}
          placeholder="直接粘贴对方微信/QQ 发来的整段邀请文案，或 FD-INVITE:... 邀请码"
          className="w-full rounded-xl border border-slate-200 bg-slate-50 p-3 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
        />

        {probing && (
          <div className="mt-2.5 flex items-center gap-2 text-xs text-slate-500">
            <RefreshCw className="h-3.5 w-3.5 animate-spin text-blue-500" />
            正在解析邀请码并并发探测最优线路...
          </div>
        )}

        {preview && !probing && (
          <div className="mt-3 rounded-xl border border-slate-200/90 bg-slate-50/90 p-3.5 text-xs dark:border-slate-700 dark:bg-slate-800/70">
            <div className="flex items-center justify-between">
              <span className="font-semibold text-slate-900 dark:text-white">
                对方电脑：{preview.host_name}
              </span>
              <span
                className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${
                  preview.is_expired
                    ? "bg-rose-100 text-rose-700 dark:bg-rose-500/20 dark:text-rose-300"
                    : preview.best_ip
                      ? "bg-emerald-100 text-emerald-700 dark:bg-emerald-500/20 dark:text-emerald-300"
                      : "bg-amber-100 text-amber-700 dark:bg-amber-500/20 dark:text-amber-300"
                }`}
              >
                {preview.is_expired
                  ? "邀请码已过期"
                  : preview.best_ip
                    ? preview.best_connection_kind === "lan_direct"
                      ? `局域网直连可达 (${preview.best_ip})`
                      : `跨网私网可达 (${preview.best_ip})`
                    : "暂未连通"}
              </span>
            </div>

            <div className="mt-1.5 flex items-center justify-between text-[11px] text-slate-500 dark:text-slate-400">
              <span>候选地址：{preview.candidate_ips.join(" · ")}</span>
              <span>{formatRemainingMinutes(preview.expires_at_unix)}</span>
            </div>

            {preview.needs_tailscale_join && !preview.is_expired && (
              <div className="mt-2.5 rounded-lg border border-blue-200 bg-blue-50/90 p-2.5 text-[11px] text-blue-800 dark:border-blue-500/30 dark:bg-blue-500/15 dark:text-blue-200">
                {preview.has_tailscale_auth_key ? (
                  <div className="flex items-center justify-between gap-2">
                    <span>检测到对方在外网，且此邀请已附带一键入网密钥。</span>
                    <button
                      disabled={joiningWan}
                      onClick={() => void handleJoinFromInvite()}
                      className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-blue-600 px-2.5 py-1.5 font-semibold text-white hover:bg-blue-500 disabled:opacity-60"
                    >
                      <KeyRound className="h-3 w-3" />
                      {joiningWan ? "自动入网中..." : "一键静默入网"}
                    </button>
                  </div>
                ) : (
                  <div className="flex items-center justify-between gap-2">
                    <span>对方不在当前局域网，需先加入同一跨网安全私网。</span>
                    <button
                      onClick={() => {
                        onClose();
                        onOpenWanWizard();
                      }}
                      className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-blue-600 px-2.5 py-1.5 font-semibold text-white hover:bg-blue-500"
                    >
                      <Wifi className="h-3 w-3" />
                      去跨网组网
                    </button>
                  </div>
                )}
              </div>
            )}

            {joiningWan && setupProgress && (
              <div className="mt-2.5 space-y-1">
                <div className="flex justify-between text-[11px] text-blue-700 dark:text-sky-300">
                  <span>{setupProgress.message}</span>
                  <span>{setupProgress.percent}%</span>
                </div>
                <div className="h-1.5 w-full overflow-hidden rounded-full bg-slate-200 dark:bg-slate-700">
                  <div
                    className="h-full rounded-full bg-blue-600 transition-all"
                    style={{ width: `${setupProgress.percent}%` }}
                  />
                </div>
              </div>
            )}
          </div>
        )}

        {/* Display mode preference */}
        <div className="mt-3 flex items-center justify-between rounded-xl border border-slate-200/80 bg-white px-3.5 py-2 text-xs dark:border-slate-800 dark:bg-slate-900/70">
          <span className="text-slate-600 dark:text-slate-300">协助画面显示方式</span>
          <div className="flex rounded-lg bg-slate-100 p-0.5 text-[11px] dark:bg-slate-800">
            <button
              onClick={() => setPreferWindowed(true)}
              className={`rounded-md px-2.5 py-1 font-medium ${
                preferWindowed
                  ? "bg-white text-blue-700 shadow-2xs dark:bg-slate-700 dark:text-sky-300"
                  : "text-slate-500"
              }`}
            >
              窗口模式（推荐）
            </button>
            <button
              onClick={() => setPreferWindowed(false)}
              className={`rounded-md px-2.5 py-1 font-medium ${
                !preferWindowed
                  ? "bg-white text-slate-900 shadow-2xs dark:bg-slate-700 dark:text-white"
                  : "text-slate-500"
              }`}
            >
              全屏 1:1
            </button>
          </div>
        </div>

        {error && <p className="mt-2.5 text-xs text-rose-500">{error}</p>}

        <div className="mt-4 flex justify-end gap-2">
          <button
            onClick={onClose}
            className="rounded-xl px-4 py-2 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
          >
            取消
          </button>
          <button
            disabled={
              connecting ||
              joiningWan ||
              probing ||
              !preview ||
              preview.is_expired ||
              !preview.best_ip
            }
            onClick={() => void handleConnect()}
            className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500 disabled:opacity-50"
          >
            {connecting ? (
              <RefreshCw className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Play className="h-3.5 w-3.5 fill-current" />
            )}
            {connecting ? "正在建立临时协助..." : "立即协助连接"}
          </button>
        </div>
      </div>
    </div>
  );
}
