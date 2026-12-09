import { useEffect, useState } from "react";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  Activity,
  Maximize2,
  Mic,
  MicOff,
  Minimize2,
  Monitor,
  Pin,
  Power,
  Sparkles,
  Wifi,
} from "lucide-react";
import {
  getOverlaySessionState,
  getRemoteMicState,
  setOverlayPinned,
  toggleRemoteMicPassthrough,
  triggerOverlayHotkey,
} from "../shared/api";
import type {
  ActiveOverlaySession,
  MicPassthroughState,
  StreamHotkey,
} from "../shared/types";

export default function OverlayBar() {
  const [expanded, setExpanded] = useState(true);
  const [pinned, setPinned] = useState(false);
  const [session, setSession] = useState<ActiveOverlaySession | null>(null);
  const [micState, setMicState] = useState<MicPassthroughState>({
    active: false,
    level: 0,
    error: null,
  });
  const [micBusy, setMicBusy] = useState(false);
  const [micTip, setMicTip] = useState<string | null>(null);

  useEffect(() => {
    void getOverlaySessionState().then(setSession);
    void getRemoteMicState()
      .then(setMicState)
      .catch(() => {});
    // Catch auto-enabled mic state if it activated just after initial overlay mount
    const syncMicTimer = window.setTimeout(() => {
      void getRemoteMicState()
        .then((st) => setMicState((prev) => (prev.active === st.active ? prev : st)))
        .catch(() => {});
    }, 1000);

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
    const unlistenMic = win.listen<MicPassthroughState>("overlay://mic-state", (event) => {
      setMicState(event.payload);
      if (event.payload.error) {
        setMicTip(event.payload.error);
        window.setTimeout(() => setMicTip(null), 5000);
      } else if (event.payload.active) {
        setMicTip(null);
      }
    });

    return () => {
      window.clearTimeout(syncMicTimer);
      void unlistenHover.then((fn) => fn());
      void unlistenSession.then((fn) => fn());
      void unlistenMic.then((fn) => fn());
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

  const handleToggleMic = async () => {
    if (micBusy) return;
    setMicBusy(true);
    setMicTip(null);
    try {
      const next = await toggleRemoteMicPassthrough(!micState.active);
      setMicState(next);
    } catch (err) {
      const msg = String(err).replace(/^VIRTUAL_MIC_MISSING:\s*/, "");
      setMicTip(msg);
      window.setTimeout(() => setMicTip(null), 6000);
    } finally {
      setMicBusy(false);
    }
  };

  const codecLabel = session?.video_codec_label || "HEVC 4:4:4";
  const is444 = codecLabel.includes("4:4:4");
  const isPreview = Boolean(session?.is_preview_mode);
  const monitorHotkeys: StreamHotkey[] = [
    "switch_monitor1",
    "switch_monitor2",
    "switch_monitor3",
    "switch_monitor4",
    "switch_monitor5",
    "switch_monitor6",
  ];
  const monitorIconColors = [
    "text-blue-600 dark:text-sky-400",
    "text-indigo-500 dark:text-indigo-400",
    "text-violet-500 dark:text-violet-400",
    "text-teal-500 dark:text-teal-400",
    "text-amber-500 dark:text-amber-400",
    "text-cyan-500 dark:text-cyan-400",
  ];
  const displayCount = Math.max(1, Math.min(6, session?.remote_display_count ?? 1));

  return (
    <div className="relative flex h-full w-full flex-col items-center justify-start bg-transparent">
      {/* Compact top-center pull-tab handle when collapsed (glows green when mic is live!) */}
      <div
        className={`pointer-events-none absolute top-0 left-1/2 flex h-2 w-20 -translate-x-1/2 items-center justify-center rounded-b-full border border-t-0 border-white/25 bg-slate-900/75 shadow-sm backdrop-blur-sm transition-opacity duration-150 ${
          expanded || micTip ? "opacity-0" : "opacity-90"
        }`}
      >
        <span
          className={`h-0.5 w-7 rounded-full ${
            micState.active ? "animate-pulse bg-emerald-400" : "bg-sky-400/90"
          }`}
        />
      </div>

      {/* Slim Single-Row Control Capsule (tight width minimizes dual-cursor overlap) */}
      <div
        className={`flex items-center gap-1 rounded-b-2xl border border-t-0 border-slate-200/85 bg-white/95 px-2.5 py-1.5 text-xs text-slate-700 shadow-lg backdrop-blur-md transition-all duration-150 ease-out dark:border-white/15 dark:bg-slate-900/92 dark:text-slate-100 ${
          expanded || micTip ? "translate-y-0 opacity-100" : "-translate-y-full opacity-0"
        }`}
      >
        {/* Transport status + RTT */}
        <div className="flex items-center gap-1 border-r border-slate-200 pr-2 dark:border-white/10">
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
              ? "预览"
              : session?.connection_kind === "derp_relay"
                ? "中继"
                : session?.connection_kind === "lan_direct"
                  ? "局域网"
                  : "直连"}
          </span>
          {!isPreview && session?.latency_ms != null && (
            <span className="font-mono text-[11px] text-slate-500 dark:text-slate-300">
              {session.latency_ms}ms
            </span>
          )}
        </div>

        {/* Clarity badge */}
        <div className="flex items-center gap-1 border-r border-slate-200 pr-2 dark:border-white/10">
          <span
            className={`inline-flex items-center gap-0.5 rounded-md px-1.5 py-0.5 font-mono text-[10px] font-semibold ${
              is444
                ? "bg-indigo-50 text-indigo-700 dark:bg-indigo-500/20 dark:text-indigo-300"
                : "bg-slate-100 text-slate-600 dark:bg-slate-800 dark:text-slate-300"
            }`}
          >
            {is444 && <Sparkles className="h-2.5 w-2.5" />}
            {codecLabel}
          </span>
          {session?.fps ? (
            <span className="font-mono text-[11px] text-slate-500 dark:text-slate-400">
              {session.fps}Hz
            </span>
          ) : null}
        </div>

        {/* Route A: Real Virtual Microphone Passthrough Toggle */}
        <button
          disabled={micBusy}
          onClick={() => void handleToggleMic()}
          title={
            micState.active
              ? "关闭实时麦克风透传 (Ctrl+Alt+Shift+M)"
              : "开启实时麦克风透传 (Ctrl+Alt+Shift+M)：直通被控机微信语音/小话筒/会议"
          }
          className={`inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition disabled:opacity-50 ${
            micState.active
              ? "bg-emerald-600 text-white shadow-2xs hover:bg-emerald-500"
              : "bg-slate-100 text-slate-700 hover:bg-blue-50 hover:text-blue-700 dark:bg-white/10 dark:text-slate-200 dark:hover:bg-blue-500/25"
          }`}
        >
          {micState.active ? (
            <>
              <Mic className="h-3.5 w-3.5" />
              <span>麦已开</span>
              <span
                className="ml-0.5 h-1.5 w-1.5 rounded-full bg-emerald-200 transition-transform"
                style={{ transform: `scale(${1 + Math.min(micState.level / 70, 0.8)})` }}
              />
            </>
          ) : (
            <>
              <MicOff className="h-3.5 w-3.5 text-slate-500 dark:text-slate-400" />
              <span>开麦</span>
            </>
          )}
        </button>

        {monitorHotkeys.slice(0, displayCount).map((hk, idx) => (
          <button
            key={hk}
            onClick={() => fire(hk)}
            title={
              displayCount === 1
                ? `已识别被控端 1 块显示器 (Ctrl+Alt+Shift+F1)`
                : `切换被控端第 ${idx + 1} 块显示器 (Ctrl+Alt+Shift+F${idx + 1})`
            }
            className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-lg px-1.5 py-1 font-medium transition hover:bg-slate-100 dark:hover:bg-white/10"
          >
            <Monitor className={`h-3.5 w-3.5 ${monitorIconColors[idx] ?? monitorIconColors[0]}`} />
            屏{idx + 1}
          </button>
        ))}

        <button
          onClick={() => fire("toggle_fullscreen")}
          title={
            session?.is_windowed
              ? "切回 1:1 全屏 (Ctrl+Alt+Shift+X)"
              : "切到窗口模式 (Ctrl+Alt+Shift+X)"
          }
          className="inline-flex items-center gap-1 rounded-lg px-1.5 py-1 font-medium transition hover:bg-slate-100 dark:hover:bg-white/10"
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
          className="rounded-lg p-1 text-slate-500 transition hover:bg-slate-100 hover:text-slate-800 dark:text-slate-400 dark:hover:bg-white/10"
        >
          <Activity className="h-3.5 w-3.5" />
        </button>

        <button
          onClick={togglePin}
          title={pinned ? "取消固定" : "固定顶边条"}
          className={`rounded-lg p-1 transition ${
            pinned
              ? "bg-blue-50 text-blue-600 dark:bg-blue-500/20 dark:text-sky-300"
              : "text-slate-500 hover:bg-slate-100 hover:text-slate-800 dark:text-slate-400 dark:hover:bg-white/10"
          }`}
        >
          <Pin className="h-3.5 w-3.5" />
        </button>

        <button
          onClick={() => fire("quit_stream")}
          title="安全断开连接 (Ctrl+Alt+Shift+Q)"
          className="ml-0.5 inline-flex items-center gap-1 rounded-lg bg-rose-50 px-2 py-1 font-medium text-rose-600 transition hover:bg-rose-100 dark:bg-rose-500/20 dark:text-rose-300 dark:hover:bg-rose-500/35"
        >
          <Power className="h-3.5 w-3.5" />
          断开
        </button>
      </div>

      {micTip && (
        <div className="mt-1 max-w-[600px] truncate rounded-xl bg-rose-600/95 px-3 py-1 text-[11px] font-medium text-white shadow-md">
          {micTip}
        </div>
      )}
    </div>
  );
}
