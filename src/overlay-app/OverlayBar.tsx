import { useEffect, useState } from "react";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  Activity,
  Maximize2,
  Minimize2,
  Monitor,
  Pin,
  Power,
  Sparkles,
  Wifi,
} from "lucide-react";
import {
  getOverlaySessionState,
  setOverlayPinned,
  triggerOverlayHotkey,
} from "../shared/api";
import type { ActiveOverlaySession, StreamHotkey } from "../shared/types";

export default function OverlayBar() {
  const [expanded, setExpanded] = useState(true);
  const [pinned, setPinned] = useState(false);
  const [session, setSession] = useState<ActiveOverlaySession | null>(null);

  useEffect(() => {
    void getOverlaySessionState().then(setSession);

    // Rust `overlay_manager.rs` is the single authoritative controller for expanded state,
    // click-through, and Z-order (`HWND_TOPMOST`), preventing any JS/Rust timer desync.
    const win = getCurrentWebviewWindow();
    const unlistenHover = win.listen<boolean>("overlay://hover-state", (event) => {
      setExpanded(event.payload);
    });
    const unlistenSession = win.listen<ActiveOverlaySession>(
      "overlay://session-update",
      (event) => {
        setSession(event.payload);
      },
    );

    return () => {
      void unlistenHover.then((fn) => fn());
      void unlistenSession.then((fn) => fn());
    };
  }, []);

  const fire = (hotkey: StreamHotkey) => {
    void triggerOverlayHotkey(hotkey);
  };

  const togglePin = () => {
    const next = !pinned;
    setPinned(next);
    void setOverlayPinned(next);
  };

  const codecLabel = session?.video_codec_label || "HEVC 4:4:4";
  const is444 = codecLabel.includes("4:4:4");
  const isPreview = Boolean(session?.is_preview_mode);

  return (
    <div className="relative flex h-full w-full items-start justify-center bg-transparent">
      {/* Sleek visible top-center pull-tab handle when collapsed (never invisible!) */}
      <div
        className={`pointer-events-none absolute top-0 left-1/2 flex h-2.5 w-24 -translate-x-1/2 items-center justify-center rounded-b-full border border-t-0 border-white/25 bg-slate-900/75 shadow-sm backdrop-blur-sm transition-opacity duration-200 ${
          expanded ? "opacity-0" : "opacity-90"
        }`}
      >
        <span className="h-0.5 w-8 rounded-full bg-sky-400/90" />
      </div>

      {/* Main Control Bar */}
      <div
        className={`flex items-center gap-1.5 rounded-b-2xl border border-t-0 border-slate-200/85 bg-white/95 px-3 py-2 text-xs text-slate-700 shadow-lg backdrop-blur-md transition-all duration-200 ease-out dark:border-white/15 dark:bg-slate-900/92 dark:text-slate-100 ${
          expanded ? "translate-y-0 opacity-100" : "-translate-y-full opacity-0"
        }`}
      >
        {/* Transport status + RTT */}
        <div className="flex items-center gap-1.5 border-r border-slate-200 pr-2.5 dark:border-white/10">
          <Wifi
            className={`h-3.5 w-3.5 ${
              isPreview
                ? "text-amber-500"
                : session?.connection_kind === "derp_relay"
                  ? "text-amber-500"
                  : "text-emerald-500"
            }`}
          />
          <span
            className={`font-medium ${
              isPreview
                ? "text-amber-600 dark:text-amber-400"
                : session?.connection_kind === "derp_relay"
                  ? "text-amber-600 dark:text-amber-400"
                  : "text-emerald-600 dark:text-emerald-400"
            }`}
          >
            {isPreview
              ? "样式预览"
              : session?.connection_kind === "derp_relay"
                ? "中继"
                : session?.connection_kind === "lan_direct"
                  ? "局域网直连"
                  : "P2P直连"}
          </span>
          {!isPreview && session?.latency_ms != null && (
            <span className="font-mono text-slate-600 dark:text-slate-300">
              {session.latency_ms}ms
            </span>
          )}
        </div>

        {/* Transparent Clarity Badge (HEVC 4:4:4 · 1:1 · FPS) */}
        <div className="flex items-center gap-1 border-r border-slate-200 pr-2.5 dark:border-white/10">
          <span
            className={`inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 font-mono text-[10px] font-semibold ${
              is444
                ? "bg-indigo-50 text-indigo-700 dark:bg-indigo-500/20 dark:text-indigo-300"
                : "bg-slate-100 text-slate-600 dark:bg-slate-800 dark:text-slate-300"
            }`}
          >
            {is444 && <Sparkles className="h-2.5 w-2.5" />}
            {codecLabel}
          </span>
          {session?.pixel_aligned && (
            <span className="rounded-md bg-emerald-50 px-1.5 py-0.5 font-mono text-[10px] font-semibold text-emerald-700 dark:bg-emerald-500/20 dark:text-emerald-300">
              1:1
            </span>
          )}
          {session?.fps ? (
            <span className="font-mono text-[11px] text-slate-500 dark:text-slate-400">
              {session.fps}Hz
            </span>
          ) : null}
        </div>

        <button
          onClick={() => fire("switch_monitor1")}
          title="切换主屏 (Ctrl+Alt+Shift+F1)"
          className="inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition hover:bg-slate-100 dark:hover:bg-white/10"
        >
          <Monitor className="h-3.5 w-3.5 text-blue-600 dark:text-sky-400" />
          屏幕 1
        </button>

        <button
          onClick={() => fire("switch_monitor2")}
          title="切换副屏 (Ctrl+Alt+Shift+F2)"
          className="inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition hover:bg-slate-100 dark:hover:bg-white/10"
        >
          <Monitor className="h-3.5 w-3.5 text-indigo-500 dark:text-indigo-400" />
          屏幕 2
        </button>

        <button
          onClick={() => fire("toggle_fullscreen")}
          title={
            session?.is_windowed
              ? "切回 1:1 全屏 (Ctrl+Alt+Shift+X)"
              : "切到窗口模式 (Ctrl+Alt+Shift+X)"
          }
          className="inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition hover:bg-slate-100 dark:hover:bg-white/10"
        >
          {session?.is_windowed ? (
            <>
              <Maximize2 className="h-3.5 w-3.5 text-sky-600 dark:text-sky-400" />
              全屏
            </>
          ) : (
            <>
              <Minimize2 className="h-3.5 w-3.5 text-sky-600 dark:text-sky-400" />
              窗口
            </>
          )}
        </button>

        <button
          onClick={() => fire("toggle_stats_overlay")}
          title="性能信息 (Ctrl+Alt+Shift+S)"
          className="rounded-lg p-1.5 text-slate-500 transition hover:bg-slate-100 hover:text-slate-800 dark:text-slate-400 dark:hover:bg-white/10 dark:hover:text-slate-100"
        >
          <Activity className="h-3.5 w-3.5" />
        </button>

        <button
          onClick={togglePin}
          title={pinned ? "取消固定（恢复自动收起）" : "固定顶边条不自动收起"}
          className={`rounded-lg p-1.5 transition ${
            pinned
              ? "bg-blue-50 text-blue-600 dark:bg-blue-500/20 dark:text-sky-300"
              : "text-slate-500 hover:bg-slate-100 hover:text-slate-800 dark:text-slate-400 dark:hover:bg-white/10 dark:hover:text-slate-100"
          }`}
        >
          <Pin className="h-3.5 w-3.5" />
        </button>

        <button
          onClick={() => fire("quit_stream")}
          title="安全断开连接 (Ctrl+Alt+Shift+Q)"
          className="ml-0.5 inline-flex items-center gap-1 rounded-lg bg-rose-50 px-2.5 py-1 font-medium text-rose-600 transition hover:bg-rose-100 dark:bg-rose-500/20 dark:text-rose-300 dark:hover:bg-rose-500/35"
        >
          <Power className="h-3.5 w-3.5" />
          断开
        </button>
      </div>
    </div>
  );
}
