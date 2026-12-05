import { useEffect, useState } from "react";
import {
  CheckCircle2,
  Globe,
  Hash,
  RefreshCw,
  Server,
  Share2,
  Sparkles,
  X,
} from "lucide-react";
import {
  getRelaySettings,
  importAndPairShareCode,
  saveRelaySettings,
  testRelayConnection,
} from "../shared/api";
import type { HostSetupProgressEvent, TailscaleStatus } from "../shared/types";

function formatTypingShortCode(val: string): string {
  const trimmed = val.trim();
  if (trimmed.includes("FD-SHARE:") || trimmed.startsWith("{")) return val;
  const digits = val.replace(/[^0-9]/g, "").slice(0, 8);
  if (digits.length > 4) {
    return `${digits.slice(0, 4)}-${digits.slice(4)}`;
  }
  return digits;
}

export function WanOnboardingModal({
  tailscale,
  primaryLanIp,
  setupProgress,
  onOpenHostShare,
  onCompleted,
  onShowToast,
  onClose,
}: {
  tailscale: TailscaleStatus | null;
  primaryLanIp: string | null;
  setupProgress: HostSetupProgressEvent | null;
  onOpenHostShare: () => void;
  onCompleted: () => void;
  onShowToast: (text: string, isError?: boolean) => void;
  onClose: () => void;
}) {
  const [mode, setMode] = useState<"short" | "long">("short");
  const [shortCode, setShortCode] = useState("");
  const [shareCode, setShareCode] = useState("");
  const [relayUrl, setRelayUrl] = useState("");
  const [editingRelay, setEditingRelay] = useState(false);
  const [testingRelay, setTestingRelay] = useState(false);
  const [relayNote, setRelayNote] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const isRunning = Boolean(tailscale?.installed && tailscale?.backend_state === "Running");

  useEffect(() => {
    void getRelaySettings()
      .then((s) => {
        setRelayUrl(s.relay_url);
        setEditingRelay(!s.relay_url.trim());
      })
      .catch(() => {});
  }, []);

  const handleTestAndSaveRelay = async () => {
    const trimmed = relayUrl.trim();
    if (!trimmed) {
      setError("请先填写盲信箱地址（如 https://relay.example.com 或 http://IP:8787）");
      return;
    }
    setError(null);
    setRelayNote(null);
    setTestingRelay(true);
    try {
      const health = await testRelayConnection(trimmed);
      if (!health.reachable) {
        setError(health.detail);
        return;
      }
      const saved = await saveRelaySettings(health.relay_url, null);
      setRelayUrl(saved.relay_url);
      setEditingRelay(false);
      setRelayNote(`✓ ${health.detail}`);
    } catch (err) {
      setError(String(err));
    } finally {
      setTestingRelay(false);
    }
  };

  const handleImportCode = async () => {
    const input = mode === "short" ? shortCode.trim() : shareCode.trim();
    if (!input) {
      setError(
        mode === "short"
          ? "请输入主机屏幕上显示的 8 位数字连接码（例如 4829-7316）"
          : "请粘贴办公室主机「专属连接码」生成的内容（FD-SHARE:...）",
      );
      return;
    }
    if (mode === "short" && !input.includes("FD-SHARE:") && !relayUrl.trim()) {
      setError("使用 8 位短数字码前，请先在下方填写与主机一致的盲信箱地址。");
      setEditingRelay(true);
      return;
    }
    setError(null);
    setBusy(true);
    try {
      if (mode === "short" && relayUrl.trim()) {
        await saveRelaySettings(relayUrl.trim(), null).catch(() => {});
      }
      const res = await importAndPairShareCode(
        input,
        mode === "short" && relayUrl.trim() ? relayUrl.trim() : null,
      );
      setShortCode("");
      setShareCode("");
      onCompleted();
      onShowToast(res.message);
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
      <div className="w-full max-w-lg rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
        <div className="mb-3 flex items-center justify-between">
          <div className="flex items-center gap-2">
            <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-blue-50 text-blue-600 dark:bg-blue-500/15 dark:text-blue-400">
              <Globe className="h-4 w-4" />
            </div>
            <div>
              <h2 className="text-base font-semibold text-slate-900 dark:text-white">
                跨外网一键直连
              </h2>
              <p className="text-[11px] text-slate-500 dark:text-slate-400">
                免登录、无托盘 · 敲 8 位数字码（或粘离线长码）自动入网并免密配对
              </p>
            </div>
          </div>
          <button
            disabled={busy}
            onClick={onClose}
            className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 disabled:opacity-40 dark:hover:bg-slate-800"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Status Summary Pill */}
        <div
          className={`mb-3.5 flex items-center justify-between rounded-xl border px-3.5 py-2.5 text-xs ${
            isRunning
              ? "border-emerald-200 bg-emerald-50/80 text-emerald-800 dark:border-emerald-500/30 dark:bg-emerald-500/10 dark:text-emerald-200"
              : "border-slate-200 bg-slate-50 text-slate-700 dark:border-slate-700 dark:bg-slate-800/70 dark:text-slate-200"
          }`}
        >
          <div className="flex items-center gap-2">
            {isRunning ? (
              <CheckCircle2 className="h-4 w-4 shrink-0 text-emerald-500" />
            ) : (
              <Globe className="h-4 w-4 shrink-0 text-blue-500" />
            )}
            <span className="font-medium">
              {isRunning
                ? `跨外网通道已就绪（${tailscale?.self_ipv4 ?? "--"}）`
                : primaryLanIp
                  ? `当前仅同局域网直连（${primaryLanIp}）`
                  : "当前尚未接入跨外网通道"}
            </span>
          </div>
        </div>

        {/* Mode Switcher: 8-Digit Short Code (Recommended) vs Offline Long Code */}
        <div className="rounded-2xl border border-blue-200/90 bg-blue-50/45 p-4 dark:border-blue-500/30 dark:bg-blue-500/10">
          <div className="mb-2.5 flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5 text-xs font-semibold text-slate-900 dark:text-white">
              <Sparkles className="h-4 w-4 text-blue-600" />
              我要连办公室主机（自动入网 + 免密配对）
            </div>
            <div className="flex rounded-lg bg-white/90 p-0.5 text-[11px] dark:bg-slate-800">
              <button
                type="button"
                disabled={busy}
                onClick={() => {
                  setMode("short");
                  setError(null);
                }}
                className={`inline-flex items-center gap-1 rounded-md px-2 py-1 font-medium transition ${
                  mode === "short"
                    ? "bg-blue-600 text-white shadow-2xs"
                    : "text-slate-600 dark:text-slate-300"
                }`}
              >
                <Hash className="h-3 w-3" />8 位短码
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => {
                  setMode("long");
                  setError(null);
                }}
                className={`rounded-md px-2 py-1 font-medium transition ${
                  mode === "long"
                    ? "bg-blue-600 text-white shadow-2xs"
                    : "text-slate-600 dark:text-slate-300"
                }`}
              >
                离线长码
              </button>
            </div>
          </div>

          {mode === "short" ? (
            <>
              <p className="text-[11px] leading-relaxed text-slate-600 dark:text-slate-300">
                输入办公室主机「专属连接码」显示的 <strong>8 位数字</strong>（阅后即焚、零知识端到端加密），无需登微信传长码。
              </p>
              <input
                autoFocus
                disabled={busy}
                value={shortCode}
                onChange={(e) => {
                  const raw = e.target.value;
                  if (raw.includes("FD-SHARE:")) {
                    setShareCode(raw);
                    setMode("long");
                    return;
                  }
                  setShortCode(formatTypingShortCode(raw));
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !busy) void handleImportCode();
                }}
                placeholder="4829-7316"
                className="mt-2.5 w-full rounded-xl border border-slate-200 bg-white px-4 py-3 text-center font-mono text-2xl font-bold tracking-[0.22em] text-slate-900 outline-none placeholder:text-slate-300 focus:border-blue-500 dark:border-slate-700 dark:bg-slate-900 dark:text-white dark:placeholder:text-slate-600"
              />

              {/* Compact Relay URL bar */}
              <div className="mt-2.5 rounded-xl border border-slate-200/80 bg-white/85 px-3 py-2 text-[11px] dark:border-slate-700/80 dark:bg-slate-900/70">
                {!editingRelay && relayUrl.trim() ? (
                  <div className="flex items-center justify-between gap-2 text-slate-600 dark:text-slate-300">
                    <span className="inline-flex min-w-0 items-center gap-1.5 truncate">
                      <Server className="h-3.5 w-3.5 shrink-0 text-emerald-500" />
                      <span className="truncate font-mono">盲信箱：{relayUrl}</span>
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
                      <span className="font-medium">盲信箱地址（需与主机一致）</span>
                      {relayUrl.trim() && (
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
                        value={relayUrl}
                        onChange={(e) => setRelayUrl(e.target.value)}
                        placeholder="https://relay.你的域名.com 或 http://IP:8787"
                        className="min-w-0 flex-1 rounded-lg border border-slate-200 bg-slate-50 px-2.5 py-1.5 font-mono text-[11px] outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-800"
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
            </>
          ) : (
            <>
              <p className="text-[11px] leading-relaxed text-slate-600 dark:text-slate-300">
                完全不依赖任何盲信箱服务器：粘贴办公室主机复制的 <strong>FD-SHARE:...</strong> 离线长码即可一键入网并配对。
              </p>
              <textarea
                rows={3}
                disabled={busy}
                value={shareCode}
                onChange={(e) => setShareCode(e.target.value)}
                placeholder="在此粘贴办公室主机生成的 FD-SHARE:... 专属连接码"
                className="mt-2.5 w-full rounded-xl border border-slate-200 bg-white p-3 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-900"
              />
            </>
          )}

          <div className="mt-3 flex justify-end">
            <button
              disabled={busy}
              onClick={() => void handleImportCode()}
              className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500 disabled:opacity-60"
            >
              {busy ? (
                <RefreshCw className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Sparkles className="h-3.5 w-3.5" />
              )}
              {busy ? "正在解密入网并自动配对..." : "一键导入并自动配对"}
            </button>
          </div>
        </div>

        {/* Host Shortcut */}
        <div className="mt-3 flex items-center justify-between rounded-xl border border-slate-200/90 bg-white px-4 py-3 text-xs dark:border-slate-800 dark:bg-slate-900/70">
          <div>
            <div className="font-semibold text-slate-800 dark:text-slate-100">
              本机是被控主机（如办公室台式机）？
            </div>
            <div className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
              生成 8 位数字短码或离线专属码，新电脑输码即可免密直连
            </div>
          </div>
          <button
            disabled={busy}
            onClick={() => {
              onClose();
              onOpenHostShare();
            }}
            className="inline-flex shrink-0 items-center gap-1.5 rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
          >
            <Share2 className="h-3.5 w-3.5 text-blue-600" />
            生成专属码
          </button>
        </div>

        {busy && setupProgress && (
          <div className="mt-3 space-y-1 rounded-xl bg-slate-50 p-3 dark:bg-slate-800/70">
            <div className="flex justify-between text-[11px] font-medium text-blue-700 dark:text-sky-300">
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

        {error && <p className="mt-3 whitespace-pre-wrap text-xs text-rose-500">{error}</p>}

        <div className="mt-4 flex justify-end">
          <button
            disabled={busy}
            onClick={onClose}
            className="rounded-xl px-4 py-2 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
          >
            关闭
          </button>
        </div>
      </div>
    </div>
  );
}
