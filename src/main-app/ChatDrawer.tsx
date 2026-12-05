import { useEffect, useRef, useState } from "react";
import {
  Check,
  Copy,
  FileCheck2,
  FileUp,
  Folder,
  FolderOpen,
  FolderUp,
  MessageSquare,
  RefreshCw,
  Send,
  ShieldCheck,
  Trash2,
  X,
} from "lucide-react";
import {
  clearChatHistory,
  openReceivedFilesDir,
  pickLocalFilesToSend,
  pickLocalFolderToSend,
  revealFileInExplorer,
  sendChatText,
  sendFileToDevice,
} from "../shared/api";
import type { ChatMessage, FileTransferProgress, PickedFileInfo } from "../shared/types";

interface ChatDrawerProps {
  peerIp: string;
  peerName: string;
  isOnline: boolean;
  hasSavedPwd: boolean;
  messages: ChatMessage[];
  dragOver: boolean;
  pendingDropItems: PickedFileInfo[];
  onConsumeDropItems: () => void;
  fileProgress: FileTransferProgress | null;
  onMessagesCleared: (peerIp: string) => void;
  onPasswordSaved: () => void;
  onOpenFileManager?: () => void;
  onShowToast: (text: string, isError?: boolean) => void;
  onClose: () => void;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes < 1024 * 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }
  return `${(bytes / (1024 * 1024 * 1024 * 1024)).toFixed(2)} TB`;
}

export default function ChatDrawer({
  peerIp,
  peerName,
  isOnline,
  hasSavedPwd,
  messages,
  dragOver,
  pendingDropItems,
  onConsumeDropItems,
  fileProgress,
  onMessagesCleared,
  onPasswordSaved,
  onOpenFileManager,
  onShowToast,
  onClose,
}: ChatDrawerProps) {
  const [draft, setDraft] = useState("");
  const [pwdInput, setPwdInput] = useState("");
  const [overridePwd, setOverridePwd] = useState(!hasSavedPwd);
  const [sendingText, setSendingText] = useState(false);
  const [batchStatus, setBatchStatus] = useState<{ current: number; total: number; name: string } | null>(
    null,
  );
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const bottomRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    setOverridePwd(!hasSavedPwd);
  }, [hasSavedPwd, peerIp]);

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages.length, batchStatus]);

  const effectivePassword = (): string | null => {
    if (hasSavedPwd && !overridePwd) return null;
    const trimmed = pwdInput.trim();
    return trimmed.length > 0 ? trimmed : null;
  };

  const handleAuthError = (err: unknown) => {
    const msg = String(err);
    if (msg.includes("SAVED_PASSWORD_REJECTED") || msg.includes("NEEDS_PASSWORD")) {
      setOverridePwd(true);
      setPwdInput("");
      setErrorMsg(msg.replace(/^(SAVED_PASSWORD_REJECTED|NEEDS_PASSWORD):\s*/, ""));
    } else {
      setErrorMsg(msg);
    }
  };

  const handleSendText = async () => {
    const text = draft.trim();
    if (!text || sendingText) return;
    const pwd = effectivePassword();
    if ((!hasSavedPwd || overridePwd) && !pwd) {
      setErrorMsg("首次向该设备发消息请输入上方对方的 6 位连接密码（验证一次后永久免密）");
      return;
    }

    setErrorMsg(null);
    setSendingText(true);
    try {
      await sendChatText(peerIp, pwd, text);
      setDraft("");
      if (pwd) {
        setOverridePwd(false);
        setPwdInput("");
        onPasswordSaved();
      }
    } catch (err) {
      handleAuthError(err);
    } finally {
      setSendingText(false);
    }
  };

  const sendItemsBatch = async (items: PickedFileInfo[]) => {
    if (items.length === 0 || batchStatus) return;
    const pwd = effectivePassword();
    if ((!hasSavedPwd || overridePwd) && !pwd) {
      setErrorMsg("首次发送文件/文件夹请输入上方对方的 6 位连接密码（验证一次后永久免密）");
      return;
    }

    setErrorMsg(null);
    let currentPwd: string | null = pwd;
    let successCount = 0;

    for (let i = 0; i < items.length; i++) {
      const item = items[i];
      setBatchStatus({ current: i + 1, total: items.length, name: item.file_name });
      try {
        await sendFileToDevice(peerIp, currentPwd, item.path);
        successCount += 1;
        if (currentPwd) {
          currentPwd = null; // saved to DPAPI on first item; remaining items reuse DPAPI seamlessly
          setOverridePwd(false);
          setPwdInput("");
          onPasswordSaved();
        }
      } catch (err) {
        handleAuthError(err);
        break;
      }
    }

    setBatchStatus(null);
    if (successCount > 0) {
      onShowToast(
        items.length === 1
          ? `已发送「${items[0].file_name}」给 ${peerName}`
          : `已成功发送 ${successCount}/${items.length} 项内容给 ${peerName}`,
      );
    }
  };

  useEffect(() => {
    if (pendingDropItems.length > 0 && !batchStatus) {
      const items = [...pendingDropItems];
      onConsumeDropItems();
      void sendItemsBatch(items);
    }
  }, [pendingDropItems]);

  const handlePickFiles = async () => {
    try {
      const items = await pickLocalFilesToSend();
      if (items.length > 0) {
        await sendItemsBatch(items);
      }
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handlePickFolder = async () => {
    try {
      const folder = await pickLocalFolderToSend();
      if (folder) {
        await sendItemsBatch([folder]);
      }
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handleCopyText = async (id: string, text: string) => {
    await navigator.clipboard.writeText(text);
    setCopiedId(id);
    setTimeout(() => setCopiedId((cur) => (cur === id ? null : cur)), 1500);
  };

  const handleOpenItemLocation = async (path: string | null) => {
    try {
      if (path) {
        await revealFileInExplorer(path);
      } else {
        await openReceivedFilesDir();
      }
    } catch {
      await openReceivedFilesDir().catch(() => {});
    }
  };

  const handleClear = async () => {
    try {
      await clearChatHistory(peerIp);
      onMessagesCleared(peerIp);
      onShowToast("已清空与该设备的本地聊天记录");
    } catch (err) {
      onShowToast(String(err), true);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-end bg-slate-900/35 backdrop-blur-xs">
      <div className="relative flex h-full w-full max-w-[490px] flex-col border-l border-slate-200 bg-[#f6f8fb] shadow-2xl dark:border-slate-800 dark:bg-slate-950">
        {/* Drag-and-drop overlay */}
        {dragOver && (
          <div className="pointer-events-none absolute inset-3 z-40 flex flex-col items-center justify-center rounded-2xl border-2 border-dashed border-blue-500 bg-blue-50/92 text-center backdrop-blur-xs dark:bg-slate-900/92">
            <div className="mb-2 flex h-12 w-12 items-center justify-center rounded-2xl bg-blue-600 text-white shadow-md">
              <FolderUp className="h-6 w-6" />
            </div>
            <div className="text-sm font-semibold text-blue-800 dark:text-sky-300">
              松开即可直传给 {peerName}
            </div>
            <div className="mt-1 text-xs text-blue-600/80 dark:text-slate-400">
              支持单个/多个文件及整个文件夹（自动原样还原目录结构）
            </div>
          </div>
        )}

        {/* Drawer Header */}
        <div className="flex shrink-0 items-center justify-between border-b border-slate-200/85 bg-white px-4 py-3.5 dark:border-slate-800 dark:bg-slate-900">
          <div className="flex min-w-0 items-center gap-2.5">
            <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-blue-50 text-blue-600 dark:bg-blue-500/15 dark:text-sky-400">
              <MessageSquare className="h-4 w-4" />
            </div>
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <span className="truncate text-sm font-semibold text-slate-900 dark:text-white">
                  {peerName}
                </span>
                <span
                  className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[10px] font-medium ${
                    isOnline
                      ? "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300"
                      : "bg-slate-100 text-slate-500 dark:bg-slate-800 dark:text-slate-400"
                  }`}
                >
                  <span
                    className={`h-1.5 w-1.5 rounded-full ${
                      isOnline ? "bg-emerald-500" : "bg-slate-400"
                    }`}
                  />
                  {isOnline ? "内网直连" : "等待在线"}
                </span>
              </div>
              <div className="truncate font-mono text-[11px] text-slate-400 dark:text-slate-500">
                {peerIp}:47995 · 点对点直传对话 · 零第三方服务器
              </div>
            </div>
          </div>

          <div className="flex shrink-0 items-center gap-1">
            {onOpenFileManager && (
              <button
                onClick={onOpenFileManager}
                title="切换到双栏双向文件互传（自由浏览双方磁盘并指定保存位置）"
                className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-slate-50 px-2 py-1 text-[11px] font-medium text-slate-700 transition hover:border-blue-300 hover:bg-blue-50 hover:text-blue-700 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:border-blue-500/40 dark:hover:text-sky-300"
              >
                <FolderOpen className="h-3.5 w-3.5 text-amber-500" />
                双向文件
              </button>
            )}
            {messages.length > 0 && (
              <button
                onClick={() => void handleClear()}
                title="清空本地对话记录"
                className="rounded-lg p-1.5 text-slate-400 transition hover:bg-slate-100 hover:text-rose-500 dark:hover:bg-slate-800"
              >
                <Trash2 className="h-4 w-4" />
              </button>
            )}
            <button
              onClick={onClose}
              title="关闭对话"
              className="rounded-lg p-1.5 text-slate-400 transition hover:bg-slate-100 hover:text-slate-700 dark:hover:bg-slate-800 dark:hover:text-slate-200"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>

        {/* Compact DPAPI Password Status / One-Time Input Strip */}
        <div className="shrink-0 border-b border-slate-200/70 bg-white/80 px-4 py-2 text-xs dark:border-slate-800/80 dark:bg-slate-900/70">
          {hasSavedPwd && !overridePwd ? (
            <div className="flex items-center justify-between text-[11px] text-emerald-700 dark:text-emerald-300">
              <span className="inline-flex items-center gap-1.5">
                <ShieldCheck className="h-3.5 w-3.5" />
                已免密记住该设备连接密码（DPAPI 本地加密）
              </span>
              <button
                type="button"
                onClick={() => setOverridePwd(true)}
                className="font-medium text-slate-500 hover:text-blue-600 dark:text-slate-400 dark:hover:text-sky-400"
              >
                更换密码
              </button>
            </div>
          ) : (
            <div className="flex items-center gap-2">
              <input
                type="text"
                value={pwdInput}
                onChange={(e) => setPwdInput(e.target.value)}
                placeholder="首次发消息/文件请输入对方 8 位专属码或 6 位密码（互绑后自动双向免密）"
                className="min-w-0 flex-1 rounded-lg border border-slate-200 bg-slate-50 px-2.5 py-1.5 font-mono text-xs tracking-wider outline-none placeholder:font-sans placeholder:text-[11px] placeholder:tracking-normal focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800"
              />
              {hasSavedPwd && (
                <button
                  type="button"
                  onClick={() => {
                    setOverridePwd(false);
                    setPwdInput("");
                    setErrorMsg(null);
                  }}
                  className="shrink-0 text-[11px] text-blue-600 hover:underline dark:text-sky-400"
                >
                  取消
                </button>
              )}
            </div>
          )}
        </div>

        {/* Chat Messages Timeline */}
        <div className="flex-1 space-y-3 overflow-y-auto px-4 py-4">
          {messages.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center px-6 text-center">
              <div className="mb-3 flex h-12 w-12 items-center justify-center rounded-2xl bg-blue-50 text-blue-500 dark:bg-blue-500/15 dark:text-sky-400">
                <MessageSquare className="h-6 w-6" />
              </div>
              <div className="text-sm font-medium text-slate-700 dark:text-slate-200">
                开始和「{peerName}」直接对话
              </div>
              <p className="mt-1 text-xs leading-relaxed text-slate-400 dark:text-slate-500">
                支持直接发文字、多选文件和整文件夹直传（或把文件/文件夹直接拖进本窗口），所有消息与文件只在两台电脑之间点对点传输，不经过任何第三方服务器。
              </p>
            </div>
          ) : (
            messages.map((msg) => {
              const isOut = msg.direction === "outgoing";
              const isFileOrFolder = msg.kind === "file" || msg.kind === "folder";
              const isFolder = msg.kind === "folder";

              return (
                <div
                  key={msg.id}
                  className={`flex flex-col ${isOut ? "items-end" : "items-start"}`}
                >
                  <div className="mb-1 flex items-center gap-1.5 px-1 text-[10px] text-slate-400 dark:text-slate-500">
                    {!isOut && <span className="font-medium text-slate-500 dark:text-slate-400">{msg.sender_name}</span>}
                    <span>{msg.timestamp}</span>
                  </div>

                  {isFileOrFolder ? (
                    <div
                      className={`w-[285px] rounded-2xl border p-3 shadow-2xs ${
                        isOut
                          ? "border-blue-200 bg-blue-50/85 dark:border-blue-500/35 dark:bg-blue-500/15"
                          : "border-slate-200 bg-white dark:border-slate-800 dark:bg-slate-900"
                      }`}
                    >
                      <div className="flex items-start gap-2.5">
                        <div
                          className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-xl ${
                            isFolder
                              ? "bg-amber-100 text-amber-600 dark:bg-amber-500/20 dark:text-amber-300"
                              : "bg-emerald-100 text-emerald-600 dark:bg-emerald-500/20 dark:text-emerald-300"
                          }`}
                        >
                          {isFolder ? (
                            <Folder className="h-4.5 w-4.5" />
                          ) : (
                            <FileCheck2 className="h-4.5 w-4.5" />
                          )}
                        </div>
                        <div className="min-w-0 flex-1">
                          <div className="truncate text-xs font-semibold text-slate-900 dark:text-white">
                            {msg.file_name || msg.text}
                          </div>
                          <div className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
                            {isFolder
                              ? `文件夹 · 共 ${msg.item_count ?? 0} 个文件`
                              : "文件"}
                            {msg.size_bytes != null ? ` · ${formatBytes(msg.size_bytes)}` : ""}
                          </div>
                        </div>
                      </div>

                      <div className="mt-2.5 flex items-center justify-between border-t border-slate-200/70 pt-2 text-[11px] dark:border-slate-700/60">
                        <span className="text-emerald-600 dark:text-emerald-400">
                          {isOut ? "已送达 · SHA256 校验通过" : "已接收 · SHA256 校验通过"}
                        </span>
                        <button
                          onClick={() => void handleOpenItemLocation(msg.file_path)}
                          className="inline-flex items-center gap-1 font-medium text-blue-600 hover:underline dark:text-sky-400"
                        >
                          <FolderOpen className="h-3 w-3" />
                          打开位置
                        </button>
                      </div>
                    </div>
                  ) : (
                    <div className="group relative max-w-[82%]">
                      <div
                        className={`rounded-2xl px-3.5 py-2.5 text-xs leading-relaxed break-words whitespace-pre-wrap shadow-2xs ${
                          isOut
                            ? "rounded-br-md bg-blue-600 text-white"
                            : "rounded-bl-md border border-slate-200/90 bg-white text-slate-800 dark:border-slate-800 dark:bg-slate-900 dark:text-slate-100"
                        }`}
                      >
                        {msg.text}
                      </div>
                      <button
                        onClick={() => void handleCopyText(msg.id, msg.text)}
                        title="复制消息内容"
                        className={`absolute top-1.5 rounded-md p-1 opacity-0 shadow-2xs transition group-hover:opacity-100 ${
                          isOut
                            ? "-left-7 bg-white text-slate-500 hover:text-blue-600 dark:bg-slate-800 dark:text-slate-300"
                            : "-right-7 bg-white text-slate-500 hover:text-blue-600 dark:bg-slate-800 dark:text-slate-300"
                        }`}
                      >
                        {copiedId === msg.id ? (
                          <Check className="h-3 w-3 text-emerald-500" />
                        ) : (
                          <Copy className="h-3 w-3" />
                        )}
                      </button>
                    </div>
                  )}
                </div>
              );
            })
          )}
          <div ref={bottomRef} />
        </div>

        {/* Live Transfer Progress inside Chat */}
        {batchStatus && (
          <div className="shrink-0 border-t border-slate-200/80 bg-blue-50/70 px-4 py-2.5 text-xs dark:border-slate-800 dark:bg-blue-500/10">
            <div className="flex items-center justify-between text-[11px] text-slate-700 dark:text-slate-200">
              <span className="truncate pr-2 font-medium">
                正在发送 ({batchStatus.current}/{batchStatus.total})：{batchStatus.name}
              </span>
              <span className="shrink-0 font-mono text-blue-700 dark:text-sky-300">
                {fileProgress?.stage === "packing"
                  ? fileProgress.sent_bytes > 0
                    ? `打包中 ${formatBytes(fileProgress.sent_bytes)}`
                    : "零压缩打包中..."
                  : fileProgress?.stage === "hashing"
                    ? fileProgress.total_bytes > 0
                      ? `校验中 ${Math.min(100, Math.round((fileProgress.sent_bytes / fileProgress.total_bytes) * 100))}%`
                      : "计算校验码..."
                    : fileProgress?.stage === "verifying"
                      ? "对方校验还原中..."
                      : fileProgress
                        ? `${fileProgress.speed_mbps.toFixed(1)} MB/s`
                        : "准备中..."}
              </span>
            </div>
            <div className="mt-1.5 h-1.5 w-full overflow-hidden rounded-full bg-slate-200 dark:bg-slate-700">
              <div
                className="h-full rounded-full bg-blue-600 transition-all duration-150"
                style={{
                  width: `${
                    fileProgress && fileProgress.total_bytes > 0
                      ? Math.min(
                          100,
                          Math.round((fileProgress.sent_bytes / fileProgress.total_bytes) * 100),
                        )
                      : 20
                  }%`,
                }}
              />
            </div>
          </div>
        )}

        {/* Inline Error */}
        {errorMsg && (
          <div className="shrink-0 border-t border-rose-200 bg-rose-50 px-4 py-2 text-xs text-rose-600 dark:border-rose-500/30 dark:bg-rose-500/15 dark:text-rose-300">
            {errorMsg}
          </div>
        )}

        {/* Bottom WeChat-style Input Composer */}
        <div className="shrink-0 border-t border-slate-200/85 bg-white px-4 pt-2.5 pb-3.5 dark:border-slate-800 dark:bg-slate-900">
          <div className="mb-2 flex items-center justify-between">
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                disabled={Boolean(batchStatus)}
                onClick={() => void handlePickFiles()}
                className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-slate-50 px-2.5 py-1 text-[11px] font-medium text-slate-700 transition hover:border-blue-300 hover:bg-blue-50/70 hover:text-blue-700 disabled:opacity-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:text-sky-300"
              >
                <FileUp className="h-3.5 w-3.5" />
                发文件（多选）
              </button>
              <button
                type="button"
                disabled={Boolean(batchStatus)}
                onClick={() => void handlePickFolder()}
                className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-slate-50 px-2.5 py-1 text-[11px] font-medium text-slate-700 transition hover:border-amber-300 hover:bg-amber-50/70 hover:text-amber-700 disabled:opacity-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:text-amber-300"
              >
                <FolderUp className="h-3.5 w-3.5" />
                发文件夹
              </button>
            </div>
            <span className="text-[10px] text-slate-400 dark:text-slate-500">
              可拖入文件/文件夹 · Enter 发送
            </span>
          </div>

          <div className="flex items-end gap-2">
            <textarea
              rows={2}
              value={draft}
              disabled={sendingText}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  void handleSendText();
                }
              }}
              placeholder={`发消息给 ${peerName}...`}
              className="min-h-[54px] max-h-28 flex-1 resize-none rounded-xl border border-slate-200 bg-slate-50 px-3 py-2 text-xs leading-relaxed outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-800 dark:focus:bg-slate-900"
            />
            <button
              type="button"
              disabled={sendingText || !draft.trim()}
              onClick={() => void handleSendText()}
              className="inline-flex h-10 shrink-0 items-center gap-1.5 rounded-xl bg-blue-600 px-4 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500 disabled:opacity-50"
            >
              {sendingText ? (
                <RefreshCw className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Send className="h-3.5 w-3.5" />
              )}
              发送
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
