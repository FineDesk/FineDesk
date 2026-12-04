import { useState } from "react";
import {
  CheckCircle2,
  Globe,
  RefreshCw,
  Share2,
  Sparkles,
  X,
} from "lucide-react";
import { importAndPairShareCode } from "../shared/api";
import type { HostSetupProgressEvent, TailscaleStatus } from "../shared/types";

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
  const [shareCode, setShareCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const isRunning = Boolean(tailscale?.installed && tailscale?.backend_state === "Running");

  const handleImportCode = async () => {
    const trimmed = shareCode.trim();
    if (!trimmed) {
      setError("请粘贴办公室主机「专属连接码」生成的内容（FD-SHARE:...）");
      return;
    }
    setError(null);
    setBusy(true);
    try {
      const res = await importAndPairShareCode(trimmed);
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
                免登录、无托盘 · 主机生成一段专属码，新电脑粘贴即可自动入网并免密配对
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
          className={`mb-4 flex items-center justify-between rounded-xl border px-3.5 py-2.5 text-xs ${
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

        {/* Single-step Client Paste Box */}
        <div className="rounded-2xl border border-blue-200/90 bg-blue-50/45 p-4 dark:border-blue-500/30 dark:bg-blue-500/10">
          <div className="flex items-center gap-1.5 text-xs font-semibold text-slate-900 dark:text-white">
            <Sparkles className="h-4 w-4 text-blue-600" />
            我要连办公室主机：粘贴专属连接码即可一键免密
          </div>
          <p className="mt-1 text-[11px] leading-relaxed text-slate-600 dark:text-slate-300">
            在办公室主机点底栏「专属连接码」复制一整段码，粘到这里后将自动完成：<strong>静默入网 → 添加电脑 → 记住密码 → 自动配对</strong>，全程无需登录网页。
          </p>
          <textarea
            rows={3}
            disabled={busy}
            value={shareCode}
            onChange={(e) => setShareCode(e.target.value)}
            placeholder="在此粘贴办公室主机生成的 FD-SHARE:... 专属连接码"
            className="mt-2.5 w-full rounded-xl border border-slate-200 bg-white p-3 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-900"
          />
          <div className="mt-2.5 flex justify-end">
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
              {busy ? "正在入网并自动配对..." : "一键导入并自动配对"}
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
              一键生成包含本机连接密码的专属码，发给笔记本粘贴即可免密直连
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
