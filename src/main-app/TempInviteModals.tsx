import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  Check,
  Clock,
  Copy,
  ExternalLink,
  Globe,
  Hash,
  Headphones,
  KeyRound,
  Link2,
  Play,
  RefreshCw,
  Server,
  ShieldCheck,
  Trash2,
  UserPlus,
  Wifi,
  X,
} from "lucide-react";
import {
  claimRelayShortCode,
  connectWithTempInvite,
  createTempInvite,
  getRelaySettings,
  getSavedHostWanAuthKey,
  openExternalUrl,
  parseInviteCode,
  publishInviteShortCode,
  revokeRelayShortCode,
  revokeTempInvite,
  saveRelaySettings,
  startAuthKeyClipboardWatch,
  stopAuthKeyClipboardWatch,
} from "../shared/api";
import type {
  CapturedAuthKeyEvent,
  HostSetupProgressEvent,
  ParsedInvitePreview,
  ShortCodeDepositResult,
  TempInviteView,
} from "../shared/types";

function formatRemainingMinutes(expiresAtUnix: number): string {
  const nowSec = Math.floor(Date.now() / 1000);
  const diff = expiresAtUnix - nowSec;
  if (diff <= 0) return "已过期";
  const mins = Math.ceil(diff / 60);
  return `剩余约 ${mins} 分钟`;
}

function formatCountdownMmSs(expiresAtUnix: number, nowSec: number): string {
  const diff = Math.max(0, expiresAtUnix - nowSec);
  const m = Math.floor(diff / 60);
  const s = diff % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

function formatUnixClock(ts: number): string {
  try {
    const d = new Date(ts * 1000);
    return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  } catch {
    return "--:--";
  }
}

function isEightDigitInput(raw: string): boolean {
  const cleaned = raw.trim().replace(/[-\s_\u3000—–]/g, "");
  return /^\d{8}$/.test(cleaned);
}

function formatShortTyping(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed.includes("FD-INVITE:") || trimmed.length > 16) return raw;
  const digits = raw.replace(/[^0-9]/g, "").slice(0, 8);
  return digits.length > 4 ? `${digits.slice(0, 4)}-${digits.slice(4)}` : digits;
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
  const [watchingClipboard, setWatchingClipboard] = useState<boolean>(false);
  const [creating, setCreating] = useState<boolean>(false);
  const [revoking, setRevoking] = useState<boolean>(false);
  const [copiedMode, setCopiedMode] = useState<"text" | "code" | "short" | null>(null);
  const [error, setError] = useState<string | null>(null);

  // P0 short-code state for active temporary invite
  const [relayUrl, setRelayUrl] = useState<string>("");
  const [shortDeposit, setShortDeposit] = useState<ShortCodeDepositResult | null>(null);
  const [publishingShort, setPublishingShort] = useState<boolean>(false);
  const [nowSec, setNowSec] = useState<number>(() => Math.floor(Date.now() / 1000));

  useEffect(() => {
    void getSavedHostWanAuthKey()
      .then((k) => {
        if (k) setAuthKeyInput(k);
      })
      .catch(() => {});
    void getRelaySettings()
      .then((s) => setRelayUrl(s.relay_url))
      .catch(() => {});
  }, []);

  useEffect(() => {
    if (!shortDeposit) return;
    const id = window.setInterval(() => {
      setNowSec(Math.floor(Date.now() / 1000));
    }, 1000);
    return () => window.clearInterval(id);
  }, [shortDeposit]);

  // P1: Scoped lock-free clipboard watcher when cross-net AuthKey panel is open
  useEffect(() => {
    if (!showCrossNetKey || activeInvite) {
      if (watchingClipboard) {
        setWatchingClipboard(false);
        void stopAuthKeyClipboardWatch().catch(() => {});
      }
      return;
    }
    let mounted = true;
    setWatchingClipboard(true);
    void startAuthKeyClipboardWatch().catch(() => {});
    const unlisten = listen<CapturedAuthKeyEvent>("host://auth-key-captured", (ev) => {
      if (!mounted) return;
      setAuthKeyInput(ev.payload.auth_key);
      setWatchingClipboard(false);
      onShowToast(`已无锁自动捕获跨外网密钥（${ev.payload.key_preview}）`);
    });
    return () => {
      mounted = false;
      setWatchingClipboard(false);
      void stopAuthKeyClipboardWatch().catch(() => {});
      void unlisten.then((fn) => fn());
    };
  }, [showCrossNetKey, activeInvite]);

  const handlePublishShortCode = async (inviteCode: string) => {
    if (!relayUrl.trim()) return;
    setPublishingShort(true);
    setError(null);
    try {
      if (shortDeposit) {
        void revokeRelayShortCode(shortDeposit.slot_id, shortDeposit.relay_url).catch(() => {});
      }
      const dep = await publishInviteShortCode(inviteCode, relayUrl.trim());
      setShortDeposit(dep);
      setNowSec(Math.floor(Date.now() / 1000));
    } catch (err) {
      setError(String(err));
    } finally {
      setPublishingShort(false);
    }
  };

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
      if (relayUrl.trim()) {
        void handlePublishShortCode(inv.invite_code);
      }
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
      if (shortDeposit) {
        await revokeRelayShortCode(shortDeposit.slot_id, shortDeposit.relay_url).catch(() => {});
        setShortDeposit(null);
      }
      await revokeTempInvite();
      onInviteUpdated(null);
      onShowToast("已撤销临时邀请并清理访客临时权限");
    } catch (err) {
      setError(String(err));
    } finally {
      setRevoking(false);
    }
  };

  const handleCopy = async (content: string, mode: "text" | "code" | "short") => {
    await navigator.clipboard.writeText(content);
    setCopiedMode(mode);
    setTimeout(() => setCopiedMode(null), 2000);
    onShowToast(
      mode === "short"
        ? "已复制 8 位临时数字码（5 分钟有效、阅后即焚）"
        : mode === "text"
          ? "已复制完整邀请文案，直接粘贴发给对方即可"
          : "已复制临时邀请码",
    );
  };

  const shortExpired = shortDeposit ? nowSec >= shortDeposit.expires_at_unix : false;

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
                发起临时邀请（邀请别人协助我）
              </h2>
              <p className="text-[11px] text-slate-500 dark:text-slate-400">
                生成 8 位临时码（阅后即焚），对方在「添加电脑」输入即可直连，断开自动失效解绑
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
                      ? "等待协助方输入 8 位码或邀请码连接..."
                      : `已由「${activeInvite.guest_name ?? activeInvite.guest_ip ?? "协助方"}」接入协助中`}
                  </span>
                </div>
                <span className="inline-flex items-center gap-1 rounded-full bg-white/90 px-2.5 py-0.5 text-[11px] font-medium text-slate-600 dark:bg-slate-800 dark:text-slate-300">
                  <Clock className="h-3 w-3 text-blue-500" />
                  有效至 {formatUnixClock(activeInvite.expires_at_unix)}（
                  {formatRemainingMinutes(activeInvite.expires_at_unix)}）
                </span>
              </div>

              {/* P0: 8-Digit Temporary Short Code Box */}
              {relayUrl.trim() && (
                <div className="mt-3 rounded-xl border border-indigo-200/90 bg-white px-3.5 py-2.5 dark:border-indigo-500/35 dark:bg-slate-900/90">
                  <div className="flex items-center justify-between text-[11px]">
                    <span className="inline-flex items-center gap-1 font-semibold text-indigo-700 dark:text-indigo-300">
                      <Hash className="h-3 w-3" />8 位临时数字码（盲信箱零知识加密 · 取一次即焚）
                    </span>
                    {shortDeposit && (
                      <span
                        className={`font-mono ${
                          shortExpired ? "text-rose-500" : "text-slate-500 dark:text-slate-400"
                        }`}
                      >
                        {shortExpired
                          ? "短码已过期"
                          : `剩余 ${formatCountdownMmSs(shortDeposit.expires_at_unix, nowSec)}`}
                      </span>
                    )}
                  </div>
                  <div className="mt-1.5 flex items-center justify-between gap-2">
                    {shortDeposit && !shortExpired ? (
                      <>
                        <div className="font-mono text-2xl font-bold tracking-[0.2em] text-indigo-700 dark:text-sky-300">
                          {shortDeposit.formatted_code}
                        </div>
                        <div className="flex items-center gap-1.5">
                          <button
                            type="button"
                            onClick={() => void handleCopy(shortDeposit.formatted_code, "short")}
                            className="inline-flex items-center gap-1 rounded-lg bg-indigo-600 px-2.5 py-1.5 text-[11px] font-semibold text-white hover:bg-indigo-500"
                          >
                            {copiedMode === "short" ? (
                              <Check className="h-3 w-3" />
                            ) : (
                              <Copy className="h-3 w-3" />
                            )}
                            {copiedMode === "short" ? "已复制" : "复制 8 位码"}
                          </button>
                          <button
                            type="button"
                            disabled={publishingShort}
                            onClick={() => void handlePublishShortCode(activeInvite.invite_code)}
                            className="rounded-lg border border-slate-200 px-2 py-1.5 text-[11px] font-medium text-slate-600 hover:bg-slate-50 dark:border-slate-700 dark:text-slate-300"
                          >
                            刷新
                          </button>
                        </div>
                      </>
                    ) : (
                      <div className="flex w-full items-center justify-between text-xs text-slate-500">
                        <span>{publishingShort ? "正在加密上传至盲信箱..." : "点击生成 8 位临时短码"}</span>
                        <button
                          type="button"
                          disabled={publishingShort}
                          onClick={() => void handlePublishShortCode(activeInvite.invite_code)}
                          className="inline-flex items-center gap-1 rounded-lg bg-indigo-600 px-2.5 py-1.5 text-[11px] font-semibold text-white hover:bg-indigo-500 disabled:opacity-50"
                        >
                          <RefreshCw className={`h-3 w-3 ${publishingShort ? "animate-spin" : ""}`} />
                          {publishingShort ? "生成中..." : "生成 8 位短码"}
                        </button>
                      </div>
                    )}
                  </div>
                </div>
              )}

              <div className="mt-2.5 flex items-center justify-between rounded-xl border border-blue-200/70 bg-white px-3.5 py-2 dark:border-slate-700 dark:bg-slate-900/90">
                <div>
                  <div className="text-[11px] text-slate-400">本次独立临时密码</div>
                  <div className="mt-0.5 font-mono text-xl font-bold tracking-[0.2em] text-slate-900 dark:text-white">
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

              <div className="mt-2 flex flex-wrap items-center gap-2 text-[11px] text-slate-600 dark:text-slate-300">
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

            {/* Copyable single-line offline invite text */}
            <div>
              <label className="mb-1 block text-xs font-medium text-slate-600 dark:text-slate-300">
                离线完整邀请文案（零服务器兜底，微信/QQ 整段粘贴）
              </label>
              <textarea
                readOnly
                rows={3}
                value={activeInvite.share_text}
                className="w-full rounded-xl border border-slate-200 bg-slate-50 p-2.5 font-mono text-[11px] leading-relaxed text-slate-700 outline-none dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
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
                  仅复制长码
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
                      ? "本机已连入跨网私网。若协助方不在同一局域网，点击右侧「去生成」复制 AuthKey 后将无锁自动捕获填入。"
                      : "提示：本机当前仅在局域网模式。若需跨网协助，建议先在「专属连接码」绑定跨网密钥。"}
                  </p>
                  <div className="flex gap-2">
                    <input
                      type="password"
                      value={authKeyInput}
                      onChange={(e) => setAuthKeyInput(e.target.value)}
                      placeholder="可选填 tskey-auth-...（复制后自动捕获）"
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
                  {watchingClipboard && (
                    <div className="flex items-center gap-1.5 text-[11px] text-emerald-600 dark:text-emerald-400">
                      <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-emerald-500" />
                      无锁自动监听中：网页点 Copy 后自动填入，不抢占其他软件剪贴板
                    </div>
                  )}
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
  const [resolvedInviteText, setResolvedInviteText] = useState<string | null>(null);
  const [relayUrl, setRelayUrl] = useState("");
  const [claimingShort, setClaimingShort] = useState(false);
  const [probing, setProbing] = useState(false);
  const [preview, setPreview] = useState<ParsedInvitePreview | null>(null);
  const [preferWindowed, setPreferWindowed] = useState(true);
  const [connecting, setConnecting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    void getRelaySettings()
      .then((s) => setRelayUrl(s.relay_url))
      .catch(() => {});
  }, []);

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

  // Auto-probe ONLY for offline FD-INVITE long codes; NEVER auto-claim burn-after-read 8-digit codes on typing!
  useEffect(() => {
    const trimmed = rawText.trim();
    if (!trimmed) {
      setPreview(null);
      setResolvedInviteText(null);
      setError(null);
      return;
    }
    if (isEightDigitInput(trimmed) || trimmed.length <= 16) {
      // Wait for explicit click on "解密取件" so burn-after-read slot is never wasted during typing
      if (!resolvedInviteText) {
        setPreview(null);
      }
      return;
    }
    setResolvedInviteText(null);
    const timer = window.setTimeout(() => {
      void probeText(trimmed);
    }, 350);
    return () => window.clearTimeout(timer);
  }, [rawText]);

  const handleClaimShortCode = async () => {
    const trimmed = rawText.trim();
    if (!isEightDigitInput(trimmed)) {
      setError("请输入完整的 8 位数字临时码（如 4829-7316）");
      return;
    }
    if (!relayUrl.trim()) {
      setError("请先在下方填写与对方一致的盲信箱地址");
      return;
    }
    setError(null);
    setClaimingShort(true);
    try {
      await saveRelaySettings(relayUrl.trim(), null).catch(() => {});
      const claimed = await claimRelayShortCode(trimmed, relayUrl.trim());
      if (claimed.kind !== "invite") {
        setError("该 8 位码是长期「专属连接码」，请关闭后点击主界面「输入连接码」导入。");
        return;
      }
      setResolvedInviteText(claimed.payload);
      await probeText(claimed.payload);
      onShowToast("已从盲信箱安全解密临时邀请，核对无误后即可一键连接");
    } catch (err) {
      setError(String(err));
    } finally {
      setClaimingShort(false);
    }
  };

  const handleConnect = async () => {
    const targetPayload = resolvedInviteText ?? rawText;
    setError(null);
    setConnecting(true);
    try {
      const cfg = await connectWithTempInvite(targetPayload, preferWindowed);
      onShowToast(`已进入临时远程画面 · ${cfg.width}×${cfg.height} @ ${cfg.fps}Hz`);
      onConnected();
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setConnecting(false);
    }
  };

  const looksLikeShortCode = isEightDigitInput(rawText) && !resolvedInviteText;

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
                临时远程连接（8 位短码 / 离线全能码）
              </h2>
              <p className="text-[11px] text-slate-500 dark:text-slate-400">
                输入对方 8 位临时数字码或粘贴 FD-INVITE 长码即可免密连接，断开立即失效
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
          rows={3}
          disabled={connecting || claimingShort}
          value={rawText}
          onChange={(e) => {
            setResolvedInviteText(null);
            setRawText(formatShortTyping(e.target.value));
          }}
          placeholder="直接输入 8 位临时数字码（如 4829-7316），或粘贴 FD-INVITE:... 离线邀请文案"
          className="w-full rounded-xl border border-slate-200 bg-slate-50 p-3 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
        />

        {looksLikeShortCode && (
          <div className="mt-2.5 space-y-2 rounded-xl border border-indigo-200/80 bg-indigo-50/50 p-3 dark:border-indigo-500/30 dark:bg-indigo-500/10">
            <div className="flex items-center justify-between gap-2 text-xs">
              <span className="inline-flex items-center gap-1.5 font-medium text-indigo-800 dark:text-indigo-200">
                <Hash className="h-3.5 w-3.5" />
                已识别 8 位临时短码（阅后即焚，请点右侧按钮解密取件）
              </span>
              <button
                type="button"
                disabled={claimingShort}
                onClick={() => void handleClaimShortCode()}
                className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-indigo-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-60"
              >
                {claimingShort && <RefreshCw className="h-3 w-3 animate-spin" />}
                {claimingShort ? "解密取件中..." : "解密取件"}
              </button>
            </div>
            <div className="flex items-center gap-2 text-[11px]">
              <Server className="h-3.5 w-3.5 shrink-0 text-slate-400" />
              <input
                disabled={claimingShort}
                value={relayUrl}
                onChange={(e) => setRelayUrl(e.target.value)}
                placeholder="盲信箱地址（如 https://relay.example.com 或 http://IP:8787）"
                className="min-w-0 flex-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 font-mono text-[11px] outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-900"
              />
            </div>
          </div>
        )}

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
                  <div className="flex items-center gap-2">
                    <KeyRound className="h-3.5 w-3.5 shrink-0 text-blue-600" />
                    <span>已识别跨网临时全能码！直接点下方「一键免密连接」即可自动入网并直连。</span>
                  </div>
                ) : (
                  <div className="flex items-center justify-between gap-2">
                    <span>对方不在当前局域网且临时码未附带跨网密钥，请先通过专属码接入跨外网。</span>
                    <button
                      onClick={() => {
                        onClose();
                        onOpenWanWizard();
                      }}
                      className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-blue-600 px-2.5 py-1.5 font-semibold text-white hover:bg-blue-500"
                    >
                      <Wifi className="h-3 w-3" />
                      去跨网连接
                    </button>
                  </div>
                )}
              </div>
            )}

            {connecting && setupProgress && (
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
              probing ||
              claimingShort ||
              !preview ||
              preview.is_expired ||
              (!preview.best_ip && !preview.has_tailscale_auth_key)
            }
            onClick={() => void handleConnect()}
            className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500 disabled:opacity-50"
          >
            {connecting ? (
              <RefreshCw className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Play className="h-3.5 w-3.5 fill-current" />
            )}
            {connecting ? "正在免密连接..." : "一键免密连接"}
          </button>
        </div>
      </div>
    </div>
  );
}
