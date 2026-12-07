import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  AlertTriangle,
  CheckCircle2,
  Loader2,
  Play,
  RefreshCw,
  Server,
  Shield,
  ShieldCheck,
  Square,
  Trash2,
  Wrench,
  XCircle,
} from "lucide-react";

export type ServiceInstallAction =
  | "install_and_start"
  | "start"
  | "stop"
  | "uninstall"
  | "repair";

export interface WindowsServiceProbe {
  service_name: string;
  installed: boolean;
  running: boolean;
  current_state:
    | "running"
    | "stopped"
    | "start_pending"
    | "stop_pending"
    | "not_installed"
    | "unknown"
    | string;
  start_type_auto: boolean;
  binary_path: string | null;
  matches_current_exe: boolean;
}

export interface DaemonAutoStartStatusView {
  enabled: boolean;
  matches_current_exe: boolean;
  starts_minimized: boolean;
  blocked_by_task_manager?: boolean;
  running_from_temp_dir?: boolean;
  registered_command: string | null;
  current_exe_path: string;
  service_installed?: boolean;
  service_running?: boolean;
  service_start_auto?: boolean;
  service_matches_current_exe?: boolean;
  service_binary_path?: string | null;
  autostart_mode?:
    | "service_and_tray"
    | "service_only"
    | "tray_only"
    | "disabled"
    | string;
}

export interface DaemonRuntimeStatus {
  daemon_running: boolean;
  session_mode: string;
  started_at_unix: number;
  bridge_owner: "daemon" | "tray_ui" | "stopped" | string;
  tray_ui_pid: number | null;
  last_heartbeat_unix: number | null;
  sunshine_guard_ok: boolean;
  sunshine_guard_detail: string;
  tailscale_guard_ok: boolean;
  tailscale_guard_detail: string;
  wol_helper_active: boolean;
  prelogin_events: string[];
}

export interface DaemonCombinedStatusView {
  service: WindowsServiceProbe;
  autostart: DaemonAutoStartStatusView;
  daemon_ipc_reachable: boolean;
  daemon_runtime: DaemonRuntimeStatus | null;
  bridge_owner: "daemon" | "tray_ui" | "standalone_tray" | "offline" | string;
  tray_bridge_listening: boolean;
  prelogin_guard_summary: string;
}

export interface DaemonServiceCardProps {
  darkMode?: boolean;
  onStatusChanged?: (status: DaemonCombinedStatusView) => void;
  onShowToast?: (text: string, isError?: boolean) => void;
}

function formatAutostartModeLabel(mode?: string): {
  label: string;
  tone: "emerald" | "amber" | "slate";
} {
  switch (mode) {
    case "service_and_tray":
      return { label: "锁屏前服务 + 桌面托盘双保险", tone: "emerald" };
    case "service_only":
      return { label: "仅 Session 0 系统服务自启", tone: "emerald" };
    case "tray_only":
      return { label: "仅登录后托盘自启（锁屏态离线）", tone: "amber" };
    default:
      return { label: "未启用开机自启", tone: "slate" };
  }
}

function formatBridgeOwnerLabel(owner: string): string {
  switch (owner) {
    case "daemon":
      return "Session 0 系统守护托管中（:47995）";
    case "tray_ui":
      return "已由桌面托盘 UI 平滑接管（:47995）";
    case "standalone_tray":
      return "桌面托盘独立监听中（:47995）";
    default:
      return "核心通道未监听";
  }
}

export function DaemonServiceCard({
  darkMode = false,
  onStatusChanged,
  onShowToast,
}: DaemonServiceCardProps) {
  const [status, setStatus] = useState<DaemonCombinedStatusView | null>(null);
  const [loading, setLoading] = useState(true);
  const [actionBusy, setActionBusy] = useState<string | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [showEvents, setShowEvents] = useState(false);

  const fetchStatus = useCallback(
    async (silent = false) => {
      if (!silent) {
        setLoading(true);
      }
      try {
        const res = await invoke<DaemonCombinedStatusView>("get_daemon_service_status");
        setStatus(res);
        setErrorMsg(null);
        onStatusChanged?.(res);
      } catch (err) {
        setErrorMsg(String(err));
      } finally {
        if (!silent) {
          setLoading(false);
        }
      }
    },
    [onStatusChanged],
  );

  useEffect(() => {
    void fetchStatus(false);
    const timer = window.setInterval(() => {
      void fetchStatus(true);
    }, 8000);
    return () => window.clearInterval(timer);
  }, [fetchStatus]);

  const handleServiceAction = async (action: ServiceInstallAction) => {
    setActionBusy(action);
    setErrorMsg(null);
    try {
      const updated = await invoke<DaemonCombinedStatusView>(
        "set_windows_service_daemon",
        { action },
      );
      setStatus(updated);
      onStatusChanged?.(updated);
      const labelMap: Record<ServiceInstallAction, string> = {
        install_and_start: "已安装并启动 FineDesk 系统守护服务（重启停在锁屏页也可远控）",
        start: "已启动 FineDesk 系统守护服务",
        stop: "已停止 FineDesk 系统守护服务",
        uninstall: "已卸载 FineDesk 系统守护服务",
        repair: "已修复并重启 FineDesk 系统守护服务",
      };
      onShowToast?.(labelMap[action], false);
    } catch (err) {
      const msg = String(err);
      setErrorMsg(msg);
      onShowToast?.(msg, true);
    } finally {
      setActionBusy(null);
    }
  };

  const handleSyncConfig = async () => {
    setActionBusy("sync");
    setErrorMsg(null);
    try {
      await invoke("sync_daemon_service_config");
      await fetchStatus(true);
      onShowToast?.("已同步最新主机凭据与网络配置到 Session 0 守护服务", false);
    } catch (err) {
      const msg = String(err);
      setErrorMsg(msg);
      onShowToast?.(msg, true);
    } finally {
      setActionBusy(null);
    }
  };

  const cardBg = darkMode
    ? "border-slate-800 bg-slate-900/70 text-slate-100"
    : "border-slate-200 bg-white text-slate-900";
  const subText = darkMode ? "text-slate-400" : "text-slate-500";
  const panelBg = darkMode
    ? "border-slate-800 bg-slate-950/60"
    : "border-slate-200/80 bg-slate-50";

  const svc = status?.service;
  const rt = status?.daemon_runtime;
  const modeInfo = formatAutostartModeLabel(status?.autostart.autostart_mode);
  const needsRepair = Boolean(
    svc?.installed && (!svc.matches_current_exe || !svc.start_type_auto),
  );
  const busy = actionBusy !== null;

  return (
    <div className={`rounded-2xl border p-4 shadow-sm transition-colors ${cardBg}`}>
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex items-start gap-3">
          <div
            className={`flex h-10 w-10 shrink-0 items-center justify-center rounded-xl ${
              svc?.running
                ? "bg-emerald-500/15 text-emerald-500"
                : svc?.installed
                  ? "bg-amber-500/15 text-amber-500"
                  : "bg-slate-500/15 text-slate-400"
            }`}
          >
            <Server className="h-5 w-5" />
          </div>
          <div>
            <div className="flex flex-wrap items-center gap-2">
              <h3 className="text-sm font-semibold">
                锁屏前系统守护服务（Session 0）
              </h3>
              {svc?.running ? (
                <span className="inline-flex items-center gap-1 rounded-full bg-emerald-500/15 px-2 py-0.5 text-[11px] font-medium text-emerald-500">
                  <CheckCircle2 className="h-3 w-3" />
                  运行中
                </span>
              ) : svc?.installed ? (
                <span className="inline-flex items-center gap-1 rounded-full bg-amber-500/15 px-2 py-0.5 text-[11px] font-medium text-amber-500">
                  <AlertTriangle className="h-3 w-3" />
                  已安装（未运行）
                </span>
              ) : (
                <span className="inline-flex items-center gap-1 rounded-full bg-slate-500/15 px-2 py-0.5 text-[11px] font-medium text-slate-400">
                  <XCircle className="h-3 w-3" />
                  未安装
                </span>
              )}
              {status && (
                <span
                  className={`inline-flex items-center rounded-full px-2 py-0.5 text-[11px] font-medium ${
                    modeInfo.tone === "emerald"
                      ? "bg-emerald-500/10 text-emerald-500"
                      : modeInfo.tone === "amber"
                        ? "bg-amber-500/10 text-amber-500"
                        : "bg-slate-500/10 text-slate-400"
                  }`}
                >
                  {modeInfo.label}
                </span>
              )}
            </div>
            <p className={`mt-1 text-xs ${subText}`}>
              电脑重启停在 Windows 锁屏/登录界面时自动拉起核心通道、Sunshine 与 Tailscale，登录后平滑移交托盘。
            </p>
          </div>
        </div>

        <button
          type="button"
          onClick={() => void fetchStatus(false)}
          disabled={loading || busy}
          className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-xs font-medium transition ${
            darkMode
              ? "border-slate-700 bg-slate-800 text-slate-200 hover:bg-slate-700"
              : "border-slate-200 bg-white text-slate-700 hover:bg-slate-100"
          } disabled:opacity-50`}
          title="刷新系统守护状态"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
          刷新
        </button>
      </div>

      {status && (
        <div className={`mt-3 grid gap-2 rounded-xl border p-3 text-xs sm:grid-cols-2 ${panelBg}`}>
          <div className="space-y-1">
            <div className="flex items-center gap-1.5 font-medium">
              <ShieldCheck className="h-3.5 w-3.5 text-sky-500" />
              <span>核心通道归属</span>
            </div>
            <p className={subText}>{formatBridgeOwnerLabel(status.bridge_owner)}</p>
            {rt?.tray_ui_pid && (
              <p className={`text-[11px] ${subText}`}>
                托盘接管 PID：{rt.tray_ui_pid}
                {rt.last_heartbeat_unix
                  ? ` · 最近心跳 ${new Date(rt.last_heartbeat_unix * 1000).toLocaleTimeString()}`
                  : ""}
              </p>
            )}
          </div>

          <div className="space-y-1">
            <div className="flex items-center gap-1.5 font-medium">
              <Shield className="h-3.5 w-3.5 text-emerald-500" />
              <span>锁屏前守卫状态</span>
            </div>
            <p className={subText}>{status.prelogin_guard_summary}</p>
            {rt && (
              <div className="flex flex-wrap gap-2 pt-0.5 text-[11px]">
                <span
                  className={
                    rt.sunshine_guard_ok
                      ? "text-emerald-500"
                      : rt.sunshine_guard_detail.includes("未安装")
                        ? "text-slate-400"
                        : "text-amber-500"
                  }
                >
                  Sunshine:{" "}
                  {rt.sunshine_guard_ok
                    ? "正常"
                    : rt.sunshine_guard_detail.includes("未安装")
                      ? "未开启被控"
                      : "异常"}
                </span>
                <span className={rt.tailscale_guard_ok ? "text-emerald-500" : "text-amber-500"}>
                  Tailscale: {rt.tailscale_guard_ok ? "正常" : "异常"}
                </span>
                {rt.wol_helper_active && (
                  <span className="text-sky-500">WoL 代理待命</span>
                )}
              </div>
            )}
          </div>
        </div>
      )}

      {needsRepair && svc && (
        <div className="mt-2.5 flex items-center gap-2 rounded-xl border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-500">
          <AlertTriangle className="h-4 w-4 shrink-0" />
          <span>
            检测到服务启动项或程序路径与当前 FineDesk.exe 不一致（{svc.binary_path ?? "未知"}），建议点击「修复服务」。
          </span>
        </div>
      )}

      {errorMsg && (
        <div className="mt-2.5 flex items-start gap-2 rounded-xl border border-rose-500/30 bg-rose-500/10 px-3 py-2 text-xs text-rose-500">
          <XCircle className="mt-0.5 h-4 w-4 shrink-0" />
          <span className="break-all">{errorMsg}</span>
        </div>
      )}

      <div className="mt-3 flex flex-wrap items-center gap-2">
        {!svc?.installed ? (
          <button
            type="button"
            disabled={busy || loading}
            onClick={() => void handleServiceAction("install_and_start")}
            className="inline-flex items-center gap-1.5 rounded-xl bg-sky-600 px-3 py-1.5 text-xs font-medium text-white shadow-sm transition hover:bg-sky-500 disabled:opacity-50"
          >
            {actionBusy === "install_and_start" ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <ShieldCheck className="h-3.5 w-3.5" />
            )}
            安装并启用系统服务（需管理员授权）
          </button>
        ) : (
          <>
            {!svc.running ? (
              <button
                type="button"
                disabled={busy}
                onClick={() => void handleServiceAction("start")}
                className="inline-flex items-center gap-1.5 rounded-xl bg-emerald-600 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-emerald-500 disabled:opacity-50"
              >
                {actionBusy === "start" ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Play className="h-3.5 w-3.5" />
                )}
                启动服务
              </button>
            ) : (
              <button
                type="button"
                disabled={busy}
                onClick={() => void handleServiceAction("stop")}
                className={`inline-flex items-center gap-1.5 rounded-xl border px-3 py-1.5 text-xs font-medium transition ${
                  darkMode
                    ? "border-slate-700 bg-slate-800 text-slate-200 hover:bg-slate-700"
                    : "border-slate-200 bg-white text-slate-700 hover:bg-slate-100"
                } disabled:opacity-50`}
              >
                {actionBusy === "stop" ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Square className="h-3.5 w-3.5" />
                )}
                停止服务
              </button>
            )}

            <button
              type="button"
              disabled={busy}
              onClick={() => void handleServiceAction("repair")}
              className={`inline-flex items-center gap-1.5 rounded-xl border px-3 py-1.5 text-xs font-medium transition ${
                needsRepair
                  ? "border-amber-500/40 bg-amber-500/15 text-amber-500 hover:bg-amber-500/25"
                  : darkMode
                    ? "border-slate-700 bg-slate-800 text-slate-200 hover:bg-slate-700"
                    : "border-slate-200 bg-white text-slate-700 hover:bg-slate-100"
              } disabled:opacity-50`}
            >
              {actionBusy === "repair" ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Wrench className="h-3.5 w-3.5" />
              )}
              修复服务
            </button>

            {status?.daemon_ipc_reachable && (
              <button
                type="button"
                disabled={busy}
                onClick={() => void handleSyncConfig()}
                className={`inline-flex items-center gap-1.5 rounded-xl border px-3 py-1.5 text-xs font-medium transition ${
                  darkMode
                    ? "border-slate-700 bg-slate-800 text-slate-200 hover:bg-slate-700"
                    : "border-slate-200 bg-white text-slate-700 hover:bg-slate-100"
                } disabled:opacity-50`}
              >
                {actionBusy === "sync" ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <RefreshCw className="h-3.5 w-3.5" />
                )}
                同步配置到服务
              </button>
            )}

            <button
              type="button"
              disabled={busy}
              onClick={() => void handleServiceAction("uninstall")}
              className="inline-flex items-center gap-1.5 rounded-xl border border-rose-500/30 bg-rose-500/10 px-3 py-1.5 text-xs font-medium text-rose-500 transition hover:bg-rose-500/20 disabled:opacity-50"
            >
              {actionBusy === "uninstall" ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Trash2 className="h-3.5 w-3.5" />
              )}
              卸载服务
            </button>
          </>
        )}

        {rt && rt.prelogin_events.length > 0 && (
          <button
            type="button"
            onClick={() => setShowEvents((v) => !v)}
            className={`ml-auto text-[11px] underline-offset-2 hover:underline ${subText}`}
          >
            {showEvents ? "收起守护日志" : `查看守护日志（${rt.prelogin_events.length}）`}
          </button>
        )}
      </div>

      {showEvents && rt && rt.prelogin_events.length > 0 && (
        <div
          className={`mt-2.5 max-h-36 overflow-y-auto rounded-xl border p-2.5 font-mono text-[11px] ${panelBg}`}
        >
          {rt.prelogin_events.map((ev, idx) => (
            <div key={`${idx}-${ev.slice(0, 16)}`} className={`leading-relaxed ${subText}`}>
              {ev}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

export default DaemonServiceCard;
