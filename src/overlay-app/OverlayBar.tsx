import { useEffect, useRef, useState } from "react";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  Activity,
  CornerDownLeft,
  Maximize2,
  Mic,
  Minimize2,
  Monitor,
  Pin,
  Power,
  Send,
  Sparkles,
  Wifi,
  X,
} from "lucide-react";
import {
  closeOverlayVoiceInput,
  getOverlaySessionState,
  openOverlayVoiceInput,
  sendRemoteVoiceText,
  setOverlayPinned,
  triggerLocalVoiceTyping,
  triggerOverlayHotkey,
} from "../shared/api";
import type { ActiveOverlaySession, StreamHotkey } from "../shared/types";

export default function OverlayBar() {
  const [expanded, setExpanded] = useState(true);
  const [pinned, setPinned] = useState(false);
  const [session, setSession] = useState<ActiveOverlaySession | null>(null);

  // Route B: Driverless Voice-to-Text Input Drawer state
  const [voiceOpen, setVoiceOpen] = useState(false);
  const [voiceText, setVoiceText] = useState("");
  const [autoEnter, setAutoEnter] = useState(false);
  const [keepOpen, setKeepOpen] = useState(false);
  const [sendingVoice, setSendingVoice] = useState(false);
  const [voiceStatus, setVoiceStatus] = useState<{ text: string; isError?: boolean } | null>(null);
  const inputRef = useRef<HTMLTextAreaElement | null>(null);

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
    const unlistenVoice = win.listen<boolean>("overlay://voice-mode", (event) => {
      setVoiceOpen(event.payload);
      if (event.payload) {
        setVoiceStatus(null);
        window.setTimeout(() => {
          inputRef.current?.focus();
        }, 60);
      }
    });

    return () => {
      void unlistenHover.then((fn) => fn());
      void unlistenSession.then((fn) => fn());
      void unlistenVoice.then((fn) => fn());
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

  const toggleVoiceMode = async () => {
    if (voiceOpen) {
      setVoiceOpen(false);
      await closeOverlayVoiceInput().catch(() => {});
    } else {
      setVoiceStatus(null);
      setVoiceOpen(true);
      await openOverlayVoiceInput(true).catch((e) => {
        setVoiceStatus({ text: String(e), isError: true });
      });
      window.setTimeout(() => inputRef.current?.focus(), 60);
    }
  };

  const handleTriggerWinH = async () => {
    inputRef.current?.focus();
    setVoiceStatus({ text: "已唤起本机 Windows 语音键入，请直接说话（也支持本机豆包/讯飞/搜狗语音）" });
    try {
      await triggerLocalVoiceTyping();
    } catch (err) {
      setVoiceStatus({ text: String(err), isError: true });
    }
  };

  const handleSendVoice = async (overrideEnter?: boolean) => {
    const payload = voiceText.trim();
    const pressEnter = overrideEnter ?? autoEnter;
    if (!payload && !pressEnter) {
      setVoiceStatus({ text: "请先说话或输入文字后再发送", isError: true });
      inputRef.current?.focus();
      return;
    }
    setSendingVoice(true);
    setVoiceStatus(null);
    try {
      const res = await sendRemoteVoiceText(payload, pressEnter, keepOpen);
      setVoiceText("");
      if (keepOpen) {
        setVoiceStatus({ text: `✓ ${res.message}` });
        window.setTimeout(() => inputRef.current?.focus(), 80);
      } else {
        setVoiceOpen(false);
      }
    } catch (err) {
      setVoiceStatus({ text: String(err), isError: true });
    } finally {
      setSendingVoice(false);
    }
  };

  const codecLabel = session?.video_codec_label || "HEVC 4:4:4";
  const is444 = codecLabel.includes("4:4:4");
  const isPreview = Boolean(session?.is_preview_mode);

  return (
    <div className="relative flex h-full w-full flex-col items-center justify-start bg-transparent">
      {/* Sleek visible top-center pull-tab handle when collapsed (never invisible!) */}
      <div
        className={`pointer-events-none absolute top-0 left-1/2 flex h-2.5 w-24 -translate-x-1/2 items-center justify-center rounded-b-full border border-t-0 border-white/25 bg-slate-900/75 shadow-sm backdrop-blur-sm transition-opacity duration-200 ${
          expanded || voiceOpen ? "opacity-0" : "opacity-90"
        }`}
      >
        <span className="h-0.5 w-8 rounded-full bg-sky-400/90" />
      </div>

      {/* Main Control Bar */}
      <div
        className={`flex items-center gap-1.5 rounded-b-2xl border border-t-0 border-slate-200/85 bg-white/95 px-3 py-2 text-xs text-slate-700 shadow-lg backdrop-blur-md transition-all duration-200 ease-out dark:border-white/15 dark:bg-slate-900/92 dark:text-slate-100 ${
          expanded || voiceOpen ? "translate-y-0 opacity-100" : "-translate-y-full opacity-0"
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
          onClick={() => void toggleVoiceMode()}
          title="免驱动远程语音输入 (Ctrl+Alt+Shift+V)：用本机麦克风说话转文字，直接注入被控机光标处"
          className={`inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition ${
            voiceOpen
              ? "bg-blue-600 text-white shadow-2xs hover:bg-blue-500"
              : "bg-blue-50/90 text-blue-700 hover:bg-blue-100 dark:bg-blue-500/20 dark:text-sky-300 dark:hover:bg-blue-500/30"
          }`}
        >
          <Mic className="h-3.5 w-3.5" />
          语音输入
        </button>

        <button
          onClick={() => fire("switch_monitor1")}
          title="切换主屏 (Ctrl+Alt+Shift+F1)"
          className="inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition hover:bg-slate-100 dark:hover:bg-white/10"
        >
          <Monitor className="h-3.5 w-3.5 text-blue-600 dark:text-sky-400" />
          屏1
        </button>

        <button
          onClick={() => fire("switch_monitor2")}
          title="切换副屏 (Ctrl+Alt+Shift+F2)"
          className="inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition hover:bg-slate-100 dark:hover:bg-white/10"
        >
          <Monitor className="h-3.5 w-3.5 text-indigo-500 dark:text-indigo-400" />
          屏2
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

      {/* Driverless Voice-to-Text Input Drawer */}
      {voiceOpen && (
        <div className="mt-1.5 w-[620px] rounded-2xl border border-blue-200/90 bg-white/97 p-3 text-xs text-slate-700 shadow-xl backdrop-blur-md dark:border-blue-500/35 dark:bg-slate-900/95 dark:text-slate-100">
          <div className="mb-1.5 flex items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <span className="inline-flex items-center gap-1 font-semibold text-blue-700 dark:text-sky-300">
                <Mic className="h-3.5 w-3.5" />
                免驱动语音输入 → 注入「{session?.host_name ?? "被控机"}」光标处
              </span>
              <button
                type="button"
                onClick={() => void handleTriggerWinH()}
                className="rounded-md bg-blue-50 px-2 py-0.5 text-[11px] font-medium text-blue-700 transition hover:bg-blue-100 dark:bg-blue-500/20 dark:text-sky-300"
              >
                唤起语音 (Win+H)
              </button>
            </div>
            <div className="flex items-center gap-2.5 text-[11px] text-slate-500 dark:text-slate-400">
              <label className="inline-flex cursor-pointer items-center gap-1 select-none">
                <input
                  type="checkbox"
                  checked={autoEnter}
                  onChange={(e) => setAutoEnter(e.target.checked)}
                  className="h-3 w-3 rounded accent-blue-600"
                />
                发完回车
              </label>
              <label className="inline-flex cursor-pointer items-center gap-1 select-none">
                <input
                  type="checkbox"
                  checked={keepOpen}
                  onChange={(e) => setKeepOpen(e.target.checked)}
                  className="h-3 w-3 rounded accent-blue-600"
                />
                连续说
              </label>
              <button
                type="button"
                onClick={() => void toggleVoiceMode()}
                title="关闭语音输入 (Esc)"
                className="rounded-md p-0.5 text-slate-400 hover:bg-slate-100 hover:text-slate-700 dark:hover:bg-slate-800"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>

          <div className="flex items-end gap-2">
            <textarea
              ref={inputRef}
              rows={2}
              disabled={sendingVoice}
              value={voiceText}
              onChange={(e) => setVoiceText(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  e.preventDefault();
                  void toggleVoiceMode();
                } else if (e.key === "Enter" && e.ctrlKey) {
                  e.preventDefault();
                  void handleSendVoice(true);
                } else if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  void handleSendVoice();
                }
              }}
              placeholder="直接用本机麦克风语音输入（支持 Win+H / 豆包 / 讯飞 / 搜狗），Enter 上屏，Ctrl+Enter 上屏并回车，Esc 关闭"
              className="min-w-0 flex-1 resize-none rounded-xl border border-slate-200 bg-slate-50 px-3 py-1.5 text-xs leading-relaxed text-slate-900 outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:text-white dark:focus:bg-slate-900"
            />
            <div className="flex shrink-0 flex-col gap-1">
              <button
                type="button"
                disabled={sendingVoice}
                onClick={() => void handleSendVoice()}
                className="inline-flex items-center justify-center gap-1 rounded-xl bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500 disabled:opacity-50"
              >
                <Send className="h-3 w-3" />
                {sendingVoice ? "注入中" : "上屏"}
              </button>
              <button
                type="button"
                disabled={sendingVoice}
                title="注入文字并紧跟一次回车（直接发出消息）"
                onClick={() => void handleSendVoice(true)}
                className="inline-flex items-center justify-center gap-1 rounded-lg border border-slate-200 bg-white px-2 py-1 text-[10px] font-medium text-slate-600 transition hover:bg-slate-50 disabled:opacity-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300"
              >
                <CornerDownLeft className="h-2.5 w-2.5" />
                并回车
              </button>
            </div>
          </div>

          {voiceStatus && (
            <div
              className={`mt-1 truncate text-[11px] ${
                voiceStatus.isError
                  ? "text-rose-500"
                  : "text-emerald-600 dark:text-emerald-400"
              }`}
            >
              {voiceStatus.text}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
