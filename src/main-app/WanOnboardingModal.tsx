import { useState } from "react";
import {
  CheckCircle2,
  ExternalLink,
  Globe,
  KeyRound,
  Network,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  X,
} from "lucide-react";
import {
  installTailscaleOnly,
  joinTailscaleWithAuthKey,
  launchTailscaleLogin,
  openExternalUrl,
} from "../shared/api";
import type { HostSetupProgressEvent, TailscaleStatus } from "../shared/types";

export function WanOnboardingModal({
  tailscale,
  primaryLanIp,
  setupProgress,
  onCompleted,
  onShowToast,
  onClose,
}: {
  tailscale: TailscaleStatus | null;
  primaryLanIp: string | null;
  setupProgress: HostSetupProgressEvent | null;
  onCompleted: () => void;
  onShowToast: (text: string, isError?: boolean) => void;
  onClose: () => void;
}) {
  const [authKey, setAuthKey] = useState("");
  const [busyMode, setBusyMode] = useState<"authkey" | "browser" | null>(null);
  const [error, setError] = useState<string | null>(null);

  const isInstalled = Boolean(tailscale?.installed);
  const isRunning = isInstalled && tailscale?.backend_state === "Running";

  const handleAuthKeyJoin = async () => {
    const trimmed = authKey.trim();
    if (!trimmed) {
      setError("请先粘贴跨网组网密钥（tskey-auth-...）");
      return;
    }
    setError(null);
    setBusyMode("authkey");
    try {
      const st = await joinTailscaleWithAuthKey(trimmed);
      setAuthKey("");
      onCompleted();
      onShowToast(
        st.self_ipv4
          ? `跨外网组网成功！本机私网 IP：${st.self_ipv4}`
          : "跨外网组网已就绪，正在同步设备列表！",
      );
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyMode(null);
    }
  };

  const handleBrowserFlow = async () => {
    setError(null);
    setBusyMode("browser");
    try {
      if (!isInstalled) {
        await installTailscaleOnly();
        onShowToast("已静默安装安全组网并拉起登录页面，登录完成后点击刷新即可");
      } else {
        await launchTailscaleLogin();
        onShowToast("已拉起安全组网登录窗口，登录同一账号后设备将自动出现");
      }
      onCompleted();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyMode(null);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
      <div className="w-full max-w-xl rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
        <div className="mb-3 flex items-center justify-between">
          <div className="flex items-center gap-2.5">
            <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-sky-50 text-sky-600 dark:bg-sky-500/15 dark:text-sky-400">
              <Globe className="h-5 w-5" />
            </div>
            <div>
              <h2 className="text-base font-semibold text-slate-900 dark:text-white">
                跨外网傻瓜化组网中心
              </h2>
              <p className="text-[11px] text-slate-500 dark:text-slate-400">
                一次加入私网，家里 ↔ 公司 ↔ 出差自动 P2P 直连，免输 IP、零服务器月费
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

        {/* Status summary strip */}
        <div
          className={`mb-4 flex items-center justify-between rounded-xl border px-3.5 py-2.5 text-xs ${
            isRunning
              ? "border-emerald-200 bg-emerald-50/80 text-emerald-800 dark:border-emerald-500/30 dark:bg-emerald-500/10 dark:text-emerald-200"
              : "border-sky-200 bg-sky-50/80 text-sky-900 dark:border-sky-500/30 dark:bg-sky-500/10 dark:text-sky-200"
          }`}
        >
          <div className="flex items-center gap-2">
            {isRunning ? (
              <CheckCircle2 className="h-4 w-4 shrink-0 text-emerald-600" />
            ) : (
              <Network className="h-4 w-4 shrink-0 text-sky-600" />
            )}
            <span>
              {isRunning
                ? `跨外网私网已就绪 · 本机加密 IP：${tailscale?.self_ipv4 ?? "--"} · 已发现 ${tailscale?.peers.length ?? 0} 台设备`
                : isInstalled
                  ? `安全组网组件已安装（尚未登录）· 当前局域网 IP：${primaryLanIp ?? "未知"}`
                  : `当前处于纯局域网模式（${primaryLanIp ?? "同网段可用"}）· 尚未安装跨网组网组件`}
            </span>
          </div>
        </div>

        {/* Plain-Chinese explanation */}
        <div className="mb-4 grid grid-cols-2 gap-2.5 text-[11px]">
          <div className="rounded-xl border border-slate-200/80 bg-slate-50/70 p-3 dark:border-slate-800 dark:bg-slate-800/50">
            <div className="font-semibold text-slate-800 dark:text-slate-100">同局域网连接</div>
            <p className="mt-1 leading-relaxed text-slate-500 dark:text-slate-400">
              同一 Wi-Fi / 办公室网段无需任何账号，点「添加电脑」输入局域网 IP 即可 1ms 秒连。
            </p>
          </div>
          <div className="rounded-xl border border-slate-200/80 bg-slate-50/70 p-3 dark:border-slate-800 dark:bg-slate-800/50">
            <div className="font-semibold text-slate-800 dark:text-slate-100">
              跨外网连接（其实比局域网更省事）
            </div>
            <p className="mt-1 leading-relaxed text-slate-500 dark:text-slate-400">
              两台电脑加入同一个免费加密私网后，设备会自动出现在列表中，<strong>不需要记 IP、不需要开路由器端口</strong>。
            </p>
          </div>
        </div>

        {/* Path 1: Zero-browser-login 1-click AuthKey join */}
        <div className="rounded-2xl border border-blue-200/90 bg-blue-50/45 p-4 dark:border-blue-500/30 dark:bg-blue-500/10">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5 text-xs font-semibold text-slate-900 dark:text-white">
              <Sparkles className="h-4 w-4 text-blue-600" />
              方式一：粘贴组网密钥一键入网（推荐 · 免浏览器登录）
            </div>
            <button
              type="button"
              onClick={() =>
                void openExternalUrl("https://login.tailscale.com/admin/settings/keys")
              }
              className="inline-flex items-center gap-1 rounded-lg bg-white px-2.5 py-1 text-[11px] font-medium text-blue-700 shadow-2xs ring-1 ring-blue-200 hover:bg-blue-50 dark:bg-slate-800 dark:text-sky-300 dark:ring-slate-700"
            >
              <ExternalLink className="h-3 w-3" />
              打开密钥生成页
            </button>
          </div>
          <p className="mt-1.5 text-[11px] leading-relaxed text-slate-600 dark:text-slate-300">
            在常用电脑打开一次上方页面，勾选 <strong>Reusable（可复用）</strong> 生成一条{" "}
            <code className="rounded bg-white/80 px-1 py-0.5 font-mono dark:bg-slate-800">
              tskey-auth-...
            </code>{" "}
            密钥。把密钥粘到新电脑这里点一键入网，将自动离线安装组件并静默加入，<strong>新电脑全程无需翻墙登录浏览器</strong>。
          </p>

          <div className="mt-3 flex gap-2">
            <input
              type="password"
              value={authKey}
              onChange={(e) => setAuthKey(e.target.value)}
              placeholder="粘贴 tskey-auth-..."
              className="min-w-0 flex-1 rounded-xl border border-slate-200 bg-white px-3 py-2 font-mono text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-900"
            />
            <button
              disabled={busyMode !== null}
              onClick={() => void handleAuthKeyJoin()}
              className="inline-flex shrink-0 items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500 disabled:opacity-60"
            >
              {busyMode === "authkey" ? (
                <RefreshCw className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <KeyRound className="h-3.5 w-3.5" />
              )}
              {busyMode === "authkey" ? "自动入网中..." : "一键安装并自动入网"}
            </button>
          </div>
        </div>

        {/* Path 2: Standard browser login */}
        <div className="mt-3 flex items-center justify-between rounded-xl border border-slate-200/90 bg-white px-4 py-3 dark:border-slate-800 dark:bg-slate-900/70">
          <div className="text-xs">
            <div className="font-semibold text-slate-800 dark:text-slate-100">
              方式二：浏览器直接扫码 / 账号登录
            </div>
            <div className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
              {isInstalled
                ? "本机已装好组件，点右侧拉起官方登录窗口即可"
                : "自动复用体验包内置离线安装包，装完直接拉起登录"}
            </div>
          </div>
          <button
            disabled={busyMode !== null}
            onClick={() => void handleBrowserFlow()}
            className="inline-flex shrink-0 items-center gap-1.5 rounded-xl border border-slate-200 bg-slate-50 px-3.5 py-2 text-xs font-semibold text-slate-700 transition hover:bg-slate-100 disabled:opacity-60 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
          >
            {busyMode === "browser" ? (
              <RefreshCw className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <ShieldCheck className="h-3.5 w-3.5 text-emerald-500" />
            )}
            {busyMode === "browser"
              ? "处理中..."
              : isInstalled
                ? "打开浏览器登录"
                : "一键离线安装并登录"}
          </button>
        </div>

        {busyMode !== null && setupProgress && (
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
