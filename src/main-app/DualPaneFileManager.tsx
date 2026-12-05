import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  ArrowDown,
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Clock,
  File,
  FileArchive,
  FileCode,
  FileImage,
  FileMusic,
  FileSpreadsheet,
  FileText,
  FileVideo,
  Folder,
  FolderOpen,
  FolderPlus,
  HardDrive,
  Home,
  KeyRound,
  Laptop,
  MessageSquare,
  Monitor,
  RefreshCw,
  Search,
  ShieldCheck,
  Terminal,
  Trash2,
  UploadCloud,
  X,
  XCircle,
} from "lucide-react";
import {
  fmCreateLocalDir,
  fmCreateRemoteDir,
  fmDownloadFromRemoteDir,
  fmListLocalDir,
  fmListRemoteDir,
  fmUploadToRemoteDir,
  revealFileInExplorer,
} from "../shared/api";
import type {
  FileManagerTransferProgress,
  FsEntry,
  FsListResponse,
  PickedFileInfo,
} from "../shared/types";

interface DualPaneFileManagerProps {
  peerIp: string;
  peerName: string;
  isOnline: boolean;
  hasSavedPwd: boolean;
  dragOver: boolean;
  pendingDropItems: PickedFileInfo[];
  onConsumeDropItems: () => void;
  onPasswordSaved: () => void;
  onOpenChatFallback: () => void;
  onShowToast: (text: string, isError?: boolean) => void;
  onClose: () => void;
}

type SortKey = "name" | "size" | "type" | "modified";

interface PaneState {
  data: FsListResponse | null;
  pathInput: string;
  history: string[];
  historyIdx: number;
  loading: boolean;
  error: string | null;
  isLegacyHost: boolean;
  showHidden: boolean;
  search: string;
  selectedPaths: string[];
  anchorPath: string | null;
  sortKey: SortKey;
  sortAsc: boolean;
  quickOpen: boolean;
  mkdirOpen: boolean;
  mkdirName: string;
  mkdirBusy: boolean;
}

interface TransferTask {
  id: string;
  direction: "upload" | "download";
  name: string;
  isFolder: boolean;
  sourcePath: string;
  targetDir: string;
  savedPath: string | null;
  status: "queued" | "running" | "done" | "error";
  stage: string;
  sentBytes: number;
  totalBytes: number;
  speedMbps: number;
  message: string | null;
  timestamp: string;
}

function createInitialPane(): PaneState {
  return {
    data: null,
    pathInput: "",
    history: [],
    historyIdx: -1,
    loading: true,
    error: null,
    isLegacyHost: false,
    showHidden: false,
    search: "",
    selectedPaths: [],
    anchorPath: null,
    sortKey: "name",
    sortAsc: true,
    quickOpen: false,
    mkdirOpen: false,
    mkdirName: "",
    mkdirBusy: false,
  };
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

function nowHms(): string {
  const d = new Date();
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

function EntryIcon({ entry }: { entry: FsEntry }) {
  if (entry.is_drive) {
    return <HardDrive className="h-4 w-4 shrink-0 text-sky-600 dark:text-sky-400" />;
  }
  if (entry.is_dir) {
    return <Folder className="h-4 w-4 shrink-0 fill-amber-400/80 text-amber-500" />;
  }
  const t = entry.file_type;
  if (t.includes("压缩")) {
    return <FileArchive className="h-4 w-4 shrink-0 text-rose-500" />;
  }
  if (t.includes("图片")) {
    return <FileImage className="h-4 w-4 shrink-0 text-emerald-500" />;
  }
  if (t.includes("视频")) {
    return <FileVideo className="h-4 w-4 shrink-0 text-purple-500" />;
  }
  if (t.includes("音频")) {
    return <FileMusic className="h-4 w-4 shrink-0 text-pink-500" />;
  }
  if (t.includes("表格")) {
    return <FileSpreadsheet className="h-4 w-4 shrink-0 text-emerald-600" />;
  }
  if (t.includes("源码") || t.includes("配置")) {
    return <FileCode className="h-4 w-4 shrink-0 text-indigo-500" />;
  }
  if (t.includes("应用程序")) {
    return <Terminal className="h-4 w-4 shrink-0 text-blue-600 dark:text-sky-400" />;
  }
  if (t.includes("文档") || t.includes("PDF") || t.includes("Word")) {
    return <FileText className="h-4 w-4 shrink-0 text-blue-500" />;
  }
  return <File className="h-4 w-4 shrink-0 text-slate-400" />;
}

function stageLabel(task: TransferTask): string {
  if (task.status === "queued") return "排队等待中...";
  if (task.status === "done") return task.message || "传输完成（SHA256 已校验）";
  if (task.status === "error") return task.message || "传输失败";
  switch (task.stage) {
    case "packing":
      return task.sentBytes > 0
        ? `打包文件夹 ${formatBytes(task.sentBytes)} (${task.speedMbps.toFixed(1)} MB/s)`
        : "正在零压缩打包文件夹...";
    case "hashing":
      return task.speedMbps > 0
        ? `计算校验码 ${task.speedMbps.toFixed(1)} MB/s`
        : "正在计算 SHA256 校验码...";
    case "remote_preparing":
      return "等待远端打包与校验...";
    case "verifying":
      return "校验 SHA256 并写入目标位置...";
    case "downloading":
      return `拉取中 · ${task.speedMbps.toFixed(1)} MB/s`;
    case "uploading":
      return `发送中 · ${task.speedMbps.toFixed(1)} MB/s`;
    default:
      return "传输中...";
  }
}

export default function DualPaneFileManager({
  peerIp,
  peerName,
  isOnline,
  hasSavedPwd,
  dragOver,
  pendingDropItems,
  onConsumeDropItems,
  onPasswordSaved,
  onOpenChatFallback,
  onShowToast,
  onClose,
}: DualPaneFileManagerProps) {
  const [localPane, setLocalPane] = useState<PaneState>(createInitialPane);
  const [remotePane, setRemotePane] = useState<PaneState>(createInitialPane);
  const [overwriteExisting, setOverwriteExisting] = useState(false);

  // Auth bar state (only shown if peer has no saved permanent password yet or password changed)
  const [needsPwd, setNeedsPwd] = useState(!hasSavedPwd);
  const [pwdInput, setPwdInput] = useState("");
  const [authError, setAuthError] = useState<string | null>(null);
  const [verifyingPwd, setVerifyingPwd] = useState(false);

  // Bottom transfer queue & logs
  const [tasks, setTasks] = useState<TransferTask[]>([]);
  const [dockTab, setDockTab] = useState<"queue" | "logs">("queue");
  const [dockExpanded, setDockExpanded] = useState(true);

  const localReqSeqRef = useRef(0);
  const remoteReqSeqRef = useRef(0);
  const localPathRef = useRef<string | null>(null);
  const remotePathRef = useRef<string | null>(null);
  const localShowHiddenRef = useRef(false);
  const remoteShowHiddenRef = useRef(false);
  const overwriteRef = useRef(false);
  const explicitPwdRef = useRef<string | null>(null);
  const queueRef = useRef<TransferTask[]>([]);
  const processingRef = useRef(false);

  useEffect(() => {
    overwriteRef.current = overwriteExisting;
  }, [overwriteExisting]);

  useEffect(() => {
    if (hasSavedPwd) {
      setNeedsPwd(false);
    }
  }, [hasSavedPwd]);

  // Close quick dropdowns on outside click & Escape to close modal when no inline input active
  useEffect(() => {
    const onWinClick = () => {
      setLocalPane((p) => (p.quickOpen ? { ...p, quickOpen: false } : p));
      setRemotePane((p) => (p.quickOpen ? { ...p, quickOpen: false } : p));
    };
    window.addEventListener("click", onWinClick);
    return () => window.removeEventListener("click", onWinClick);
  }, []);

  const loadLocalDir = useCallback(
    async (
      targetPath: string | null,
      opts?: { showHidden?: boolean; pushHistory?: boolean; historyIdx?: number },
    ) => {
      const seq = ++localReqSeqRef.current;
      const showHidden = opts?.showHidden ?? localShowHiddenRef.current;
      localShowHiddenRef.current = showHidden;
      setLocalPane((p) => ({ ...p, loading: true, error: null, quickOpen: false }));
      try {
        const res = await fmListLocalDir(targetPath, showHidden);
        if (seq !== localReqSeqRef.current) return;
        localPathRef.current = res.current_path;
        setLocalPane((p) => {
          let nextHistory = p.history;
          let nextIdx = p.historyIdx;
          if (typeof opts?.historyIdx === "number") {
            nextIdx = opts.historyIdx;
          } else if (opts?.pushHistory !== false) {
            const cur = p.history[p.historyIdx];
            if (cur !== res.current_path) {
              nextHistory = [...p.history.slice(0, p.historyIdx + 1), res.current_path].slice(-40);
              nextIdx = nextHistory.length - 1;
            }
          }
          return {
            ...p,
            data: res,
            pathInput: res.current_path || "此电脑",
            history: nextHistory,
            historyIdx: nextIdx,
            loading: false,
            error: null,
            showHidden,
            selectedPaths: [],
            anchorPath: null,
          };
        });
      } catch (err) {
        if (seq !== localReqSeqRef.current) return;
        setLocalPane((p) => ({ ...p, loading: false, error: String(err) }));
      }
    },
    [],
  );

  const loadRemoteDir = useCallback(
    async (
      targetPath: string | null,
      opts?: {
        showHidden?: boolean;
        pushHistory?: boolean;
        historyIdx?: number;
        explicitPwd?: string | null;
      },
    ) => {
      const seq = ++remoteReqSeqRef.current;
      const showHidden = opts?.showHidden ?? remoteShowHiddenRef.current;
      remoteShowHiddenRef.current = showHidden;
      const pwdToUse = opts?.explicitPwd !== undefined ? opts.explicitPwd : explicitPwdRef.current;

      setRemotePane((p) => ({
        ...p,
        loading: true,
        error: null,
        isLegacyHost: false,
        quickOpen: false,
      }));
      try {
        const res = await fmListRemoteDir(peerIp, pwdToUse, targetPath, showHidden);
        if (seq !== remoteReqSeqRef.current) return;
        remotePathRef.current = res.current_path;
        if (pwdToUse) {
          explicitPwdRef.current = null;
          setPwdInput("");
          setNeedsPwd(false);
          setAuthError(null);
          onPasswordSaved();
        }
        setRemotePane((p) => {
          let nextHistory = p.history;
          let nextIdx = p.historyIdx;
          if (typeof opts?.historyIdx === "number") {
            nextIdx = opts.historyIdx;
          } else if (opts?.pushHistory !== false) {
            const cur = p.history[p.historyIdx];
            if (cur !== res.current_path) {
              nextHistory = [...p.history.slice(0, p.historyIdx + 1), res.current_path].slice(-40);
              nextIdx = nextHistory.length - 1;
            }
          }
          return {
            ...p,
            data: res,
            pathInput: res.current_path || "此电脑",
            history: nextHistory,
            historyIdx: nextIdx,
            loading: false,
            error: null,
            isLegacyHost: false,
            showHidden,
            selectedPaths: [],
            anchorPath: null,
          };
        });
      } catch (err) {
        if (seq !== remoteReqSeqRef.current) return;
        const msg = String(err);
        if (msg.includes("NEEDS_PASSWORD") || msg.includes("SAVED_PASSWORD_REJECTED")) {
          const clean = msg.replace(/^(NEEDS_PASSWORD|SAVED_PASSWORD_REJECTED):\s*/, "");
          setNeedsPwd(true);
          setAuthError(clean);
          setRemotePane((p) => ({ ...p, loading: false, error: clean }));
        } else if (msg.includes("LEGACY_HOST_NO_FS_BROWSER")) {
          const clean = msg.replace(/^LEGACY_HOST_NO_FS_BROWSER:\s*/, "");
          setRemotePane((p) => ({
            ...p,
            loading: false,
            error: clean,
            isLegacyHost: true,
          }));
        } else {
          setRemotePane((p) => ({ ...p, loading: false, error: msg }));
        }
      }
    },
    [peerIp, onPasswordSaved],
  );

  // Initial load on mount / peer switch
  useEffect(() => {
    void loadLocalDir(null);
    if (hasSavedPwd) {
      void loadRemoteDir(null);
    } else {
      setRemotePane((p) => ({
        ...p,
        loading: false,
        error: "请先在上方输入对方的 8 位专属连接码或 6 位本机密码，验证一次后自动永久双向免密",
      }));
    }
  }, [peerIp]);

  // Listen to real-time file manager transfer progress events
  useEffect(() => {
    const unlisten = listen<FileManagerTransferProgress>(
      "file-manager://transfer-progress",
      (ev) => {
        const p = ev.payload;
        setTasks((prev) =>
          prev.map((t) =>
            t.id === p.transfer_id
              ? {
                  ...t,
                  status: t.status === "done" || t.status === "error" ? t.status : "running",
                  stage: p.stage,
                  sentBytes: p.sent_bytes,
                  totalBytes: p.total_bytes > 0 ? p.total_bytes : t.totalBytes,
                  speedMbps: p.speed_mbps,
                }
              : t,
          ),
        );
      },
    );
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);

  const handleVerifyPassword = async () => {
    const clean = pwdInput.trim();
    if (!clean) {
      setAuthError("请输入对方的 8 位专属连接码或 6 位本机密码");
      return;
    }
    setVerifyingPwd(true);
    setAuthError(null);
    try {
      await loadRemoteDir(remotePathRef.current, { explicitPwd: clean });
    } finally {
      setVerifyingPwd(false);
    }
  };

  // Sequential background transfer worker (handles both upload & download cleanly)
  const processQueue = useCallback(async () => {
    if (processingRef.current) return;
    processingRef.current = true;
    try {
      while (queueRef.current.length > 0) {
        const next = queueRef.current.shift()!;
        setTasks((prev) =>
          prev.map((t) =>
            t.id === next.id
              ? {
                  ...t,
                  status: "running",
                  stage: next.direction === "upload" ? "hashing" : "remote_preparing",
                }
              : t,
          ),
        );

        try {
          const res =
            next.direction === "upload"
              ? await fmUploadToRemoteDir(
                  next.id,
                  peerIp,
                  explicitPwdRef.current,
                  next.sourcePath,
                  next.targetDir,
                  overwriteRef.current,
                )
              : await fmDownloadFromRemoteDir(
                  next.id,
                  peerIp,
                  explicitPwdRef.current,
                  next.sourcePath,
                  next.targetDir,
                  overwriteRef.current,
                );

          setTasks((prev) =>
            prev.map((t) =>
              t.id === next.id
                ? {
                    ...t,
                    status: "done",
                    stage: "done",
                    savedPath: res.saved_path ?? null,
                    sentBytes: res.size_bytes || t.totalBytes,
                    totalBytes: res.size_bytes || t.totalBytes,
                    message: res.message,
                    timestamp: nowHms(),
                  }
                : t,
            ),
          );

          // Auto-refresh destination pane if currently displaying the target directory
          if (
            next.direction === "upload" &&
            remotePathRef.current &&
            remotePathRef.current.toLowerCase() === next.targetDir.toLowerCase()
          ) {
            void loadRemoteDir(remotePathRef.current, { pushHistory: false });
          } else if (
            next.direction === "download" &&
            localPathRef.current &&
            localPathRef.current.toLowerCase() === next.targetDir.toLowerCase()
          ) {
            void loadLocalDir(localPathRef.current, { pushHistory: false });
          }
        } catch (err) {
          const msg = String(err);
          if (msg.includes("NEEDS_PASSWORD") || msg.includes("SAVED_PASSWORD_REJECTED")) {
            const clean = msg.replace(/^(NEEDS_PASSWORD|SAVED_PASSWORD_REJECTED):\s*/, "");
            setNeedsPwd(true);
            setAuthError(clean);
          }
          setTasks((prev) =>
            prev.map((t) =>
              t.id === next.id
                ? {
                    ...t,
                    status: "error",
                    stage: "error",
                    message: msg.replace(
                      /^(NEEDS_PASSWORD|SAVED_PASSWORD_REJECTED|LEGACY_HOST_NO_FS_BROWSER):\s*/,
                      "",
                    ),
                    timestamp: nowHms(),
                  }
                : t,
            ),
          );
        }
      }
    } finally {
      processingRef.current = false;
    }
  }, [peerIp, loadLocalDir, loadRemoteDir]);

  const enqueueTransfers = useCallback(
    (
      direction: "upload" | "download",
      items: Array<{ name: string; path: string; isFolder: boolean; sizeBytes: number }>,
      targetDir: string,
    ) => {
      if (items.length === 0) return;
      if (!targetDir.trim()) {
        onShowToast(
          direction === "upload"
            ? "请先在右侧「远端计算机」进入一个具体磁盘或文件夹，再点击发送"
            : "请先在左侧「本地计算机」进入一个具体磁盘或文件夹，再点击拉取",
          true,
        );
        return;
      }
      const now = Date.now();
      const created: TransferTask[] = items.map((item, idx) => ({
        id: `${direction}-${now}-${idx}-${Math.random().toString(36).slice(2, 7)}`,
        direction,
        name: item.name,
        isFolder: item.isFolder,
        sourcePath: item.path,
        targetDir,
        savedPath: null,
        status: "queued",
        stage: "queued",
        sentBytes: 0,
        totalBytes: item.sizeBytes,
        speedMbps: 0,
        message: null,
        timestamp: nowHms(),
      }));
      queueRef.current.push(...created);
      setTasks((prev) => [...created, ...prev].slice(0, 120));
      setDockExpanded(true);
      setDockTab("queue");
      void processQueue();
    },
    [onShowToast, processQueue],
  );

  // Drag-and-drop from Windows Explorer -> enqueue uploads directly into current Remote directory!
  useEffect(() => {
    if (pendingDropItems.length === 0) return;
    const items = [...pendingDropItems];
    onConsumeDropItems();
    const targetRemoteDir = remotePathRef.current?.trim() ?? "";
    if (!targetRemoteDir) {
      onShowToast("请先在右侧进入一个远端磁盘或文件夹，再将文件拖入上传", true);
      return;
    }
    enqueueTransfers(
      "upload",
      items.map((it) => ({
        name: it.file_name,
        path: it.path,
        isFolder: it.is_folder,
        sizeBytes: it.size_bytes,
      })),
      targetRemoteDir,
    );
    onShowToast(`已加入传输队列：${items.length} 项 → ${targetRemoteDir}`);
  }, [pendingDropItems, onConsumeDropItems, enqueueTransfers, onShowToast]);

  const sortAndFilterEntries = (pane: PaneState): FsEntry[] => {
    const raw = pane.data?.entries ?? [];
    const kw = pane.search.trim().toLowerCase();
    const filtered = kw ? raw.filter((e) => e.name.toLowerCase().includes(kw)) : raw;
    const sorted = [...filtered].sort((a, b) => {
      // Folders & drives always stay above files
      if (a.is_dir !== b.is_dir) return a.is_dir ? -1 : 1;
      let cmp = 0;
      if (pane.sortKey === "name") {
        cmp = a.name.toLowerCase().localeCompare(b.name.toLowerCase(), "zh-CN");
      } else if (pane.sortKey === "size") {
        cmp = a.size_bytes - b.size_bytes;
      } else if (pane.sortKey === "type") {
        cmp = a.file_type.localeCompare(b.file_type, "zh-CN");
      } else {
        cmp = a.modified_unix_ms - b.modified_unix_ms;
      }
      return pane.sortAsc ? cmp : -cmp;
    });
    return sorted;
  };

  const localEntries = useMemo(() => sortAndFilterEntries(localPane), [localPane]);
  const remoteEntries = useMemo(() => sortAndFilterEntries(remotePane), [remotePane]);

  const handleRowSelect = (
    side: "local" | "remote",
    entries: FsEntry[],
    entry: FsEntry,
    e: React.MouseEvent,
  ) => {
    if (entry.is_drive) return; // Drive roots are navigated via double-click, not transferred directly
    const setter = side === "local" ? setLocalPane : setRemotePane;
    setter((p) => {
      if (e.shiftKey && p.anchorPath) {
        const selectable = entries.filter((x) => !x.is_drive);
        const idxA = selectable.findIndex((x) => x.path === p.anchorPath);
        const idxB = selectable.findIndex((x) => x.path === entry.path);
        if (idxA >= 0 && idxB >= 0) {
          const [lo, hi] = idxA < idxB ? [idxA, idxB] : [idxB, idxA];
          const range = selectable.slice(lo, hi + 1).map((x) => x.path);
          return { ...p, selectedPaths: range };
        }
      }
      if (e.ctrlKey || e.metaKey) {
        const exists = p.selectedPaths.includes(entry.path);
        const next = exists
          ? p.selectedPaths.filter((x) => x !== entry.path)
          : [...p.selectedPaths, entry.path];
        return { ...p, selectedPaths: next, anchorPath: entry.path };
      }
      return { ...p, selectedPaths: [entry.path], anchorPath: entry.path };
    });
  };

  const handleToggleCheckbox = (side: "local" | "remote", entry: FsEntry) => {
    if (entry.is_drive) return;
    const setter = side === "local" ? setLocalPane : setRemotePane;
    setter((p) => {
      const exists = p.selectedPaths.includes(entry.path);
      return {
        ...p,
        selectedPaths: exists
          ? p.selectedPaths.filter((x) => x !== entry.path)
          : [...p.selectedPaths, entry.path],
        anchorPath: entry.path,
      };
    });
  };

  const handleToggleSelectAll = (side: "local" | "remote", entries: FsEntry[]) => {
    const selectable = entries.filter((x) => !x.is_drive).map((x) => x.path);
    const setter = side === "local" ? setLocalPane : setRemotePane;
    setter((p) => {
      const allSelected = selectable.length > 0 && p.selectedPaths.length === selectable.length;
      return { ...p, selectedPaths: allSelected ? [] : selectable };
    });
  };

  const handleSortClick = (side: "local" | "remote", key: SortKey) => {
    const setter = side === "local" ? setLocalPane : setRemotePane;
    setter((p) => ({
      ...p,
      sortKey: key,
      sortAsc: p.sortKey === key ? !p.sortAsc : true,
    }));
  };

  const handleCreateFolder = async (side: "local" | "remote") => {
    const pane = side === "local" ? localPane : remotePane;
    const setter = side === "local" ? setLocalPane : setRemotePane;
    const parent = pane.data?.current_path?.trim() ?? "";
    const name = pane.mkdirName.trim();
    if (!parent) {
      onShowToast("请先进入一个具体磁盘或文件夹后再新建目录", true);
      return;
    }
    if (!name) return;

    setter((p) => ({ ...p, mkdirBusy: true }));
    try {
      if (side === "local") {
        await fmCreateLocalDir(parent, name);
        setter((p) => ({ ...p, mkdirOpen: false, mkdirName: "", mkdirBusy: false }));
        void loadLocalDir(parent, { pushHistory: false });
      } else {
        await fmCreateRemoteDir(peerIp, explicitPwdRef.current, parent, name);
        setter((p) => ({ ...p, mkdirOpen: false, mkdirName: "", mkdirBusy: false }));
        void loadRemoteDir(parent, { pushHistory: false });
      }
      onShowToast(`已在${side === "local" ? "本机" : "远端"}创建文件夹「${name}」`);
    } catch (err) {
      setter((p) => ({ ...p, mkdirBusy: false }));
      onShowToast(String(err), true);
    }
  };

  const handleSendSelectedToRemote = () => {
    const selected = localEntries.filter(
      (e) => !e.is_drive && localPane.selectedPaths.includes(e.path),
    );
    const targetDir = remotePane.data?.current_path?.trim() ?? "";
    enqueueTransfers(
      "upload",
      selected.map((e) => ({
        name: e.name,
        path: e.path,
        isFolder: e.is_dir,
        sizeBytes: e.size_bytes,
      })),
      targetDir,
    );
    setLocalPane((p) => ({ ...p, selectedPaths: [] }));
  };

  const handlePullSelectedToLocal = () => {
    const selected = remoteEntries.filter(
      (e) => !e.is_drive && remotePane.selectedPaths.includes(e.path),
    );
    const targetDir = localPane.data?.current_path?.trim() ?? "";
    enqueueTransfers(
      "download",
      selected.map((e) => ({
        name: e.name,
        path: e.path,
        isFolder: e.is_dir,
        sizeBytes: e.size_bytes,
      })),
      targetDir,
    );
    setRemotePane((p) => ({ ...p, selectedPaths: [] }));
  };

  const activeOrRecentTasks = useMemo(() => tasks, [tasks]);
  const logTasks = useMemo(
    () => tasks.filter((t) => t.status === "done" || t.status === "error"),
    [tasks],
  );
  const runningCount = useMemo(
    () => tasks.filter((t) => t.status === "running" || t.status === "queued").length,
    [tasks],
  );

  const renderPane = (side: "local" | "remote") => {
    const isLocal = side === "local";
    const pane = isLocal ? localPane : remotePane;
    const setter = isLocal ? setLocalPane : setRemotePane;
    const entries = isLocal ? localEntries : remoteEntries;
    const loader = isLocal ? loadLocalDir : loadRemoteDir;
    const oppositeCurrentPath = isLocal
      ? (remotePane.data?.current_path?.trim() ?? "")
      : (localPane.data?.current_path?.trim() ?? "");

    const canBack = pane.historyIdx > 0;
    const canUp = pane.data?.parent_path !== null && pane.data?.parent_path !== undefined;
    const selectableCount = entries.filter((e) => !e.is_drive).length;
    const allSelected =
      selectableCount > 0 && pane.selectedPaths.length === selectableCount;
    const transferEnabled =
      pane.selectedPaths.length > 0 && oppositeCurrentPath.length > 0 && !pane.loading;

    const SortIndicator = ({ col }: { col: SortKey }) =>
      pane.sortKey === col ? (
        pane.sortAsc ? (
          <ArrowUp className="inline h-3 w-3 text-blue-600 dark:text-sky-400" />
        ) : (
          <ArrowDown className="inline h-3 w-3 text-blue-600 dark:text-sky-400" />
        )
      ) : null;

    return (
      <div className="flex min-h-0 min-w-0 flex-1 flex-col bg-white dark:bg-slate-950">
        {/* Pane Identity Bar */}
        <div className="flex shrink-0 items-center justify-between gap-2 border-b border-slate-200/80 bg-slate-50/75 px-3 py-2 dark:border-slate-800 dark:bg-slate-900/75">
          <div className="flex min-w-0 items-center gap-2">
            <div
              className={`flex h-7 w-7 shrink-0 items-center justify-center rounded-lg ${
                isLocal
                  ? "bg-blue-100 text-blue-600 dark:bg-blue-500/20 dark:text-sky-400"
                  : "bg-indigo-100 text-indigo-600 dark:bg-indigo-500/20 dark:text-indigo-300"
              }`}
            >
              {isLocal ? <Laptop className="h-4 w-4" /> : <Monitor className="h-4 w-4" />}
            </div>
            <div className="min-w-0">
              <div className="flex items-center gap-1.5">
                <span className="truncate text-xs font-semibold text-slate-900 dark:text-white">
                  {isLocal
                    ? pane.data?.host_name || "本机"
                    : pane.data?.host_name || peerName}
                </span>
                <span
                  className={`shrink-0 rounded-full px-1.5 py-0.5 text-[10px] font-medium ${
                    isLocal
                      ? "bg-blue-50 text-blue-700 dark:bg-blue-500/15 dark:text-sky-300"
                      : "bg-indigo-50 text-indigo-700 dark:bg-indigo-500/15 dark:text-indigo-300"
                  }`}
                >
                  {isLocal ? "本地计算机" : "远端计算机"}
                </span>
              </div>
              <div className="truncate font-mono text-[10px] text-slate-400 dark:text-slate-500">
                {isLocal
                  ? "左侧选文件 → 发往右侧远端当前目录"
                  : `${peerIp} · 右侧选文件 ← 拉回左侧本机当前目录`}
              </div>
            </div>
          </div>

          {isLocal && pane.data?.current_path && (
            <button
              type="button"
              onClick={() => void revealFileInExplorer(pane.data!.current_path).catch(() => {})}
              title="在 Windows 资源管理器中打开当前本地目录"
              className="inline-flex shrink-0 items-center gap-1 rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px] font-medium text-slate-600 hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300 dark:hover:bg-slate-700"
            >
              <FolderOpen className="h-3 w-3" />
              定位
            </button>
          )}
        </div>

        {/* Navigation Row (Home / Back / Up / Editable Path + Quick Dropdown / Refresh) */}
        <div className="flex shrink-0 items-center gap-1 border-b border-slate-200/70 px-2.5 py-1.5 dark:border-slate-800/80">
          <button
            type="button"
            disabled={pane.loading}
            onClick={() => void loader(pane.data?.default_path ?? null)}
            title="回到默认桌面"
            className="rounded-lg p-1.5 text-slate-500 transition hover:bg-slate-100 hover:text-slate-800 disabled:opacity-40 dark:text-slate-400 dark:hover:bg-slate-800 dark:hover:text-slate-100"
          >
            <Home className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            disabled={!canBack || pane.loading}
            onClick={() => {
              const targetIdx = pane.historyIdx - 1;
              const target = pane.history[targetIdx];
              if (target !== undefined) {
                void loader(target, { pushHistory: false, historyIdx: targetIdx });
              }
            }}
            title="后退"
            className="rounded-lg p-1.5 text-slate-500 transition hover:bg-slate-100 hover:text-slate-800 disabled:opacity-35 dark:text-slate-400 dark:hover:bg-slate-800 dark:hover:text-slate-100"
          >
            <ArrowLeft className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            disabled={!canUp || pane.loading}
            onClick={() => {
              if (pane.data?.parent_path !== null && pane.data?.parent_path !== undefined) {
                void loader(pane.data.parent_path);
              }
            }}
            title="返回上一级（磁盘根目录向上可切到「此电脑」切换盘符）"
            className="rounded-lg p-1.5 text-slate-500 transition hover:bg-slate-100 hover:text-slate-800 disabled:opacity-35 dark:text-slate-400 dark:hover:bg-slate-800 dark:hover:text-slate-100"
          >
            <ArrowUp className="h-3.5 w-3.5" />
          </button>

          {/* Path Bar + Quick Places Dropdown */}
          <div className="relative flex min-w-0 flex-1 items-center">
            <input
              value={pane.pathInput}
              onChange={(e) => setter((p) => ({ ...p, pathInput: e.target.value }))}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  const val = pane.pathInput.trim();
                  void loader(val === "此电脑" ? "" : val);
                }
              }}
              placeholder="输入目录路径后回车，或点右侧箭头切换磁盘..."
              className="w-full rounded-lg border border-slate-200 bg-slate-50 py-1 pr-7 pl-2.5 font-mono text-xs text-slate-800 outline-none focus:border-blue-500 focus:bg-white dark:border-slate-700 dark:bg-slate-900 dark:text-slate-100 dark:focus:bg-slate-950"
            />
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                setter((p) => ({ ...p, quickOpen: !p.quickOpen }));
              }}
              title="快捷位置与磁盘列表"
              className="absolute right-1 rounded p-1 text-slate-400 hover:bg-slate-200/70 hover:text-slate-700 dark:hover:bg-slate-800 dark:hover:text-slate-200"
            >
              <ChevronDown className="h-3.5 w-3.5" />
            </button>

            {pane.quickOpen && pane.data && (
              <div
                onClick={(e) => e.stopPropagation()}
                className="absolute top-8 right-0 left-0 z-30 max-h-64 overflow-y-auto rounded-xl border border-slate-200 bg-white p-1.5 text-xs shadow-xl dark:border-slate-700 dark:bg-slate-900"
              >
                {pane.data.quick_paths.map((qp) => (
                  <button
                    key={`${qp.kind}-${qp.path}`}
                    type="button"
                    onClick={() => void loader(qp.path)}
                    className={`flex w-full items-center justify-between gap-2 rounded-lg px-2.5 py-1.5 text-left transition hover:bg-blue-50 dark:hover:bg-slate-800 ${
                      pane.data?.current_path === qp.path
                        ? "bg-blue-50/80 font-semibold text-blue-700 dark:bg-blue-500/15 dark:text-sky-300"
                        : "text-slate-700 dark:text-slate-200"
                    }`}
                  >
                    <span className="flex min-w-0 items-center gap-2">
                      {qp.kind === "drive" || qp.kind === "computer" ? (
                        <HardDrive className="h-3.5 w-3.5 shrink-0 text-sky-500" />
                      ) : (
                        <Folder className="h-3.5 w-3.5 shrink-0 text-amber-500" />
                      )}
                      <span className="truncate">{qp.label}</span>
                    </span>
                    {qp.free_bytes != null && qp.total_bytes != null ? (
                      <span className="shrink-0 font-mono text-[10px] text-slate-400">
                        可用 {formatBytes(qp.free_bytes)} / {formatBytes(qp.total_bytes)}
                      </span>
                    ) : qp.path ? (
                      <span className="max-w-[140px] shrink-0 truncate font-mono text-[10px] text-slate-400">
                        {qp.path}
                      </span>
                    ) : null}
                  </button>
                ))}
              </div>
            )}
          </div>

          <button
            type="button"
            disabled={pane.loading}
            onClick={() => void loader(pane.data?.current_path ?? null, { pushHistory: false })}
            title="刷新目录"
            className="rounded-lg p-1.5 text-slate-500 transition hover:bg-slate-100 hover:text-slate-800 disabled:opacity-40 dark:text-slate-400 dark:hover:bg-slate-800 dark:hover:text-slate-100"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${pane.loading ? "animate-spin" : ""}`} />
          </button>
        </div>

        {/* Action Toolbar: Mirrored Send / Pull + New Folder + Search Filter */}
        <div className="flex shrink-0 items-center justify-between gap-2 border-b border-slate-200/70 bg-slate-50/40 px-2.5 py-1.5 dark:border-slate-800/80 dark:bg-slate-900/35">
          {isLocal ? (
            <>
              <div className="flex min-w-0 flex-1 items-center gap-1.5">
                <button
                  type="button"
                  disabled={!pane.data?.current_path || pane.loading}
                  onClick={() =>
                    setter((p) => ({ ...p, mkdirOpen: !p.mkdirOpen, mkdirName: "" }))
                  }
                  title="在本机当前目录新建文件夹"
                  className="inline-flex shrink-0 items-center gap-1 rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-100 disabled:opacity-40 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
                >
                  <FolderPlus className="h-3.5 w-3.5 text-amber-500" />
                  新建
                </button>
                <div className="relative min-w-0 flex-1 max-w-[200px]">
                  <Search className="pointer-events-none absolute top-1/2 left-2 h-3 w-3 -translate-y-1/2 text-slate-400" />
                  <input
                    value={pane.search}
                    onChange={(e) => setter((p) => ({ ...p, search: e.target.value }))}
                    placeholder="过滤当前目录..."
                    className="w-full rounded-lg border border-slate-200 bg-white py-1 pr-6 pl-6 text-[11px] outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-900"
                  />
                  {pane.search && (
                    <button
                      type="button"
                      onClick={() => setter((p) => ({ ...p, search: "" }))}
                      className="absolute top-1/2 right-1.5 -translate-y-1/2 text-slate-400 hover:text-slate-600"
                    >
                      <X className="h-3 w-3" />
                    </button>
                  )}
                </div>
              </div>

              <button
                type="button"
                disabled={!transferEnabled}
                onClick={handleSendSelectedToRemote}
                title={
                  !oppositeCurrentPath
                    ? "请先在右侧选择一个远端磁盘或文件夹作为目标位置"
                    : pane.selectedPaths.length === 0
                      ? "请先勾选或点选左侧要发送的文件/文件夹"
                      : `发送到远端目录：${oppositeCurrentPath}`
                }
                className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-lg bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white shadow-2xs transition hover:bg-blue-500 disabled:cursor-not-allowed disabled:bg-slate-200 disabled:text-slate-400 dark:disabled:bg-slate-800 dark:disabled:text-slate-500"
              >
                发送{pane.selectedPaths.length > 0 ? ` (${pane.selectedPaths.length})` : ""}
                <ArrowRight className="h-3.5 w-3.5" />
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                disabled={!transferEnabled}
                onClick={handlePullSelectedToLocal}
                title={
                  !oppositeCurrentPath
                    ? "请先在左侧选择一个本机磁盘或文件夹作为保存位置"
                    : pane.selectedPaths.length === 0
                      ? "请先勾选或点选右侧要拉回本机的文件/文件夹"
                      : `下载到本机目录：${oppositeCurrentPath}`
                }
                className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-lg bg-emerald-600 px-3 py-1.5 text-xs font-semibold text-white shadow-2xs transition hover:bg-emerald-500 disabled:cursor-not-allowed disabled:bg-slate-200 disabled:text-slate-400 dark:disabled:bg-slate-800 dark:disabled:text-slate-500"
              >
                <ArrowLeft className="h-3.5 w-3.5" />
                传到本机{pane.selectedPaths.length > 0 ? ` (${pane.selectedPaths.length})` : ""}
              </button>

              <div className="flex min-w-0 flex-1 items-center justify-end gap-1.5">
                <div className="relative min-w-0 flex-1 max-w-[200px]">
                  <Search className="pointer-events-none absolute top-1/2 left-2 h-3 w-3 -translate-y-1/2 text-slate-400" />
                  <input
                    value={pane.search}
                    onChange={(e) => setter((p) => ({ ...p, search: e.target.value }))}
                    placeholder="过滤当前目录..."
                    className="w-full rounded-lg border border-slate-200 bg-white py-1 pr-6 pl-6 text-[11px] outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-900"
                  />
                  {pane.search && (
                    <button
                      type="button"
                      onClick={() => setter((p) => ({ ...p, search: "" }))}
                      className="absolute top-1/2 right-1.5 -translate-y-1/2 text-slate-400 hover:text-slate-600"
                    >
                      <X className="h-3 w-3" />
                    </button>
                  )}
                </div>
                <button
                  type="button"
                  disabled={!pane.data?.current_path || pane.loading}
                  onClick={() =>
                    setter((p) => ({ ...p, mkdirOpen: !p.mkdirOpen, mkdirName: "" }))
                  }
                  title="在远端当前目录新建文件夹"
                  className="inline-flex shrink-0 items-center gap-1 rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-100 disabled:opacity-40 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
                >
                  <FolderPlus className="h-3.5 w-3.5 text-amber-500" />
                  新建
                </button>
              </div>
            </>
          )}
        </div>

        {/* Inline New Folder Input Strip */}
        {pane.mkdirOpen && (
          <div className="flex shrink-0 items-center gap-1.5 border-b border-blue-200/80 bg-blue-50/70 px-2.5 py-1.5 text-xs dark:border-blue-500/30 dark:bg-blue-500/10">
            <FolderPlus className="h-3.5 w-3.5 shrink-0 text-blue-600 dark:text-sky-400" />
            <input
              autoFocus
              disabled={pane.mkdirBusy}
              value={pane.mkdirName}
              onChange={(e) => setter((p) => ({ ...p, mkdirName: e.target.value }))}
              onKeyDown={(e) => {
                if (e.key === "Enter") void handleCreateFolder(side);
                if (e.key === "Escape") setter((p) => ({ ...p, mkdirOpen: false }));
              }}
              placeholder="输入新建文件夹名称并回车..."
              className="min-w-0 flex-1 rounded-md border border-blue-200 bg-white px-2 py-1 text-xs outline-none focus:border-blue-500 dark:border-slate-700 dark:bg-slate-900"
            />
            <button
              type="button"
              disabled={pane.mkdirBusy || !pane.mkdirName.trim()}
              onClick={() => void handleCreateFolder(side)}
              className="rounded-md bg-blue-600 px-2.5 py-1 text-[11px] font-semibold text-white hover:bg-blue-500 disabled:opacity-50"
            >
              创建
            </button>
            <button
              type="button"
              onClick={() => setter((p) => ({ ...p, mkdirOpen: false }))}
              className="rounded-md px-1.5 py-1 text-[11px] text-slate-500 hover:bg-slate-200/60 dark:hover:bg-slate-800"
            >
              取消
            </button>
          </div>
        )}

        {/* File Table */}
        <div className="min-h-0 flex-1 overflow-auto select-none">
          {pane.loading && !pane.data ? (
            <div className="flex h-full items-center justify-center gap-2 text-xs text-slate-400">
              <RefreshCw className="h-4 w-4 animate-spin" />
              正在读取{isLocal ? "本机" : "远端"}目录...
            </div>
          ) : pane.error ? (
            <div className="flex h-full flex-col items-center justify-center gap-2.5 p-6 text-center">
              <AlertTriangle className="h-7 w-7 text-amber-500" />
              <p className="max-w-xs text-xs leading-relaxed text-slate-600 dark:text-slate-300">
                {pane.error}
              </p>
              <div className="flex items-center gap-2">
                {!isLocal && pane.isLegacyHost && (
                  <button
                    type="button"
                    onClick={onOpenChatFallback}
                    className="inline-flex items-center gap-1 rounded-lg bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-blue-500"
                  >
                    <MessageSquare className="h-3.5 w-3.5" />
                    改用「对话」发文件
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => void loader(pane.data?.current_path ?? null, { pushHistory: false })}
                  className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
                >
                  <RefreshCw className="h-3.5 w-3.5" />
                  重试
                </button>
              </div>
            </div>
          ) : (
            <table className="w-full border-collapse text-left text-xs">
              <thead className="sticky top-0 z-10 border-b border-slate-200 bg-slate-50/95 text-[11px] font-medium text-slate-500 backdrop-blur-xs dark:border-slate-800 dark:bg-slate-900/95 dark:text-slate-400">
                <tr>
                  <th className="w-7 py-1.5 pl-2.5 pr-1">
                    {selectableCount > 0 && (
                      <input
                        type="checkbox"
                        checked={allSelected}
                        onChange={() => handleToggleSelectAll(side, entries)}
                        className="h-3.5 w-3.5 rounded accent-blue-600"
                      />
                    )}
                  </th>
                  <th
                    onClick={() => handleSortClick(side, "name")}
                    className="cursor-pointer py-1.5 pr-2 hover:text-slate-800 dark:hover:text-slate-200"
                  >
                    名称 <SortIndicator col="name" />
                  </th>
                  <th
                    onClick={() => handleSortClick(side, "size")}
                    className="w-20 cursor-pointer py-1.5 pr-2 text-right hover:text-slate-800 dark:hover:text-slate-200"
                  >
                    大小 <SortIndicator col="size" />
                  </th>
                  <th
                    onClick={() => handleSortClick(side, "type")}
                    className="w-20 cursor-pointer py-1.5 pr-2 hover:text-slate-800 dark:hover:text-slate-200"
                  >
                    类型 <SortIndicator col="type" />
                  </th>
                  <th
                    onClick={() => handleSortClick(side, "modified")}
                    className="w-28 cursor-pointer py-1.5 pr-2.5 hover:text-slate-800 dark:hover:text-slate-200"
                  >
                    修改时间 <SortIndicator col="modified" />
                  </th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100 dark:divide-slate-800/60">
                {entries.length === 0 ? (
                  <tr>
                    <td
                      colSpan={5}
                      className="py-10 text-center text-xs text-slate-400 dark:text-slate-500"
                    >
                      {pane.search ? "没有匹配的文件或文件夹" : "当前目录为空"}
                    </td>
                  </tr>
                ) : (
                  entries.map((entry) => {
                    const selected = pane.selectedPaths.includes(entry.path);
                    return (
                      <tr
                        key={entry.path}
                        onClick={(e) => handleRowSelect(side, entries, entry, e)}
                        onDoubleClick={() => {
                          if (entry.is_dir || entry.is_drive) {
                            void loader(entry.path);
                          }
                        }}
                        className={`cursor-pointer transition-colors ${
                          selected
                            ? "bg-blue-50/90 text-blue-950 dark:bg-blue-500/20 dark:text-white"
                            : "hover:bg-slate-50 dark:hover:bg-slate-900/70"
                        } ${entry.is_hidden ? "opacity-65" : ""}`}
                      >
                        <td
                          className="py-1.5 pl-2.5 pr-1"
                          onClick={(e) => e.stopPropagation()}
                        >
                          {!entry.is_drive && (
                            <input
                              type="checkbox"
                              checked={selected}
                              onChange={() => handleToggleCheckbox(side, entry)}
                              className="h-3.5 w-3.5 rounded accent-blue-600"
                            />
                          )}
                        </td>
                        <td className="max-w-[200px] py-1.5 pr-2">
                          <div className="flex items-center gap-1.5">
                            <EntryIcon entry={entry} />
                            <span className="truncate font-medium" title={entry.name}>
                              {entry.name}
                            </span>
                          </div>
                        </td>
                        <td className="whitespace-nowrap py-1.5 pr-2 text-right font-mono text-[11px] text-slate-500 dark:text-slate-400">
                          {entry.is_drive
                            ? entry.free_bytes != null
                              ? `余 ${formatBytes(entry.free_bytes)}`
                              : ""
                            : entry.is_dir
                              ? ""
                              : formatBytes(entry.size_bytes)}
                        </td>
                        <td className="max-w-[84px] truncate py-1.5 pr-2 text-[11px] text-slate-500 dark:text-slate-400">
                          {entry.file_type}
                        </td>
                        <td className="whitespace-nowrap py-1.5 pr-2.5 font-mono text-[10px] text-slate-400 dark:text-slate-500">
                          {entry.modified_display}
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          )}
        </div>

        {/* Pane Footer */}
        <div className="flex shrink-0 items-center justify-between border-t border-slate-200/80 bg-slate-50/70 px-3 py-1.5 text-[11px] text-slate-500 dark:border-slate-800 dark:bg-slate-900/70 dark:text-slate-400">
          <span>
            {pane.selectedPaths.length > 0
              ? `已选 ${pane.selectedPaths.length} 个对象（支持 Ctrl / Shift 多选）`
              : `共 ${entries.length} 项 · 双击进入目录`}
          </span>
          <label className="inline-flex cursor-pointer items-center gap-1.5 select-none">
            <input
              type="checkbox"
              checked={pane.showHidden}
              onChange={(e) => {
                const next = e.target.checked;
                void loader(pane.data?.current_path ?? null, {
                  showHidden: next,
                  pushHistory: false,
                });
              }}
              className="h-3.5 w-3.5 rounded accent-blue-600"
            />
            显示隐藏文件
          </label>
        </div>
      </div>
    );
  };

  return (
    <div className="fixed inset-0 z-50 flex flex-col bg-white text-slate-900 dark:bg-slate-950 dark:text-slate-100">
      {/* Drag-and-drop overlay from Windows Explorer */}
      {dragOver && (
        <div className="pointer-events-none fixed inset-4 z-50 flex flex-col items-center justify-center rounded-2xl border-2 border-dashed border-blue-500 bg-blue-50/92 text-center backdrop-blur-xs dark:bg-slate-900/92">
          <div className="mb-2 flex h-12 w-12 items-center justify-center rounded-2xl bg-blue-600 text-white shadow-md">
            <UploadCloud className="h-6 w-6" />
          </div>
          <div className="text-sm font-semibold text-blue-800 dark:text-sky-300">
            松开即可发送到右侧远端当前目录
          </div>
          <div className="mt-1 font-mono text-xs text-blue-600/80 dark:text-slate-400">
            目标位置：{remotePane.data?.current_path || "（请先在右侧选择一个目录）"}
          </div>
        </div>
      )}

      {/* Top Header Bar */}
      <header className="flex h-12 shrink-0 items-center justify-between gap-3 border-b border-slate-200 bg-white px-4 dark:border-slate-800 dark:bg-slate-900">
        <div className="flex min-w-0 items-center gap-2.5">
          <button
            type="button"
            onClick={onClose}
            className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 transition hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
          >
            <ArrowLeft className="h-3.5 w-3.5" />
            返回
          </button>
          <div className="h-4 w-px bg-slate-200 dark:bg-slate-700" />
          <div className="flex min-w-0 items-center gap-2">
            <span className="truncate text-sm font-semibold">
              双向文件互传 · {peerName}
            </span>
            <span
              className={`inline-flex shrink-0 items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium ${
                isOnline
                  ? "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300"
                  : "bg-slate-100 text-slate-500 dark:bg-slate-800 dark:text-slate-400"
              }`}
            >
              <span
                className={`h-1.5 w-1.5 rounded-full ${isOnline ? "bg-emerald-500" : "bg-slate-400"}`}
              />
              {isOnline ? "全速直连 · 不限速" : "等待在线"}
            </span>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-3 text-xs">
          <label
            title="勾选后同名文件将直接覆盖；不勾选则安全自动重命名为「文件名 (1)」"
            className="inline-flex cursor-pointer items-center gap-1.5 text-slate-600 select-none dark:text-slate-300"
          >
            <input
              type="checkbox"
              checked={overwriteExisting}
              onChange={(e) => setOverwriteExisting(e.target.checked)}
              className="h-3.5 w-3.5 rounded accent-blue-600"
            />
            同名直接覆盖
          </label>
          <button
            type="button"
            onClick={onClose}
            title="关闭文件管理器"
            className="rounded-lg p-1.5 text-slate-400 transition hover:bg-slate-100 hover:text-slate-700 dark:hover:bg-slate-800 dark:hover:text-slate-200"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      </header>

      {/* One-Time Password Bar (only when permanent trust not yet established) */}
      {needsPwd && (
        <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-amber-200 bg-amber-50/85 px-4 py-2 text-xs dark:border-amber-500/30 dark:bg-amber-500/10">
          <div className="flex min-w-0 items-center gap-2 text-amber-900 dark:text-amber-200">
            <KeyRound className="h-4 w-4 shrink-0 text-amber-600 dark:text-amber-400" />
            <span className="truncate">
              {authError || "首次浏览远端目录请输入对方的 8 位专属连接码或 6 位本机密码（验证后自动双向永久免密）"}
            </span>
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            <input
              type="text"
              value={pwdInput}
              disabled={verifyingPwd}
              onChange={(e) => setPwdInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !verifyingPwd) void handleVerifyPassword();
              }}
              placeholder="输入 8 位码或 6 位密码"
              className="w-48 rounded-lg border border-amber-300 bg-white px-2.5 py-1 font-mono text-xs outline-none focus:border-blue-500 dark:border-amber-500/40 dark:bg-slate-900"
            />
            <button
              type="button"
              disabled={verifyingPwd}
              onClick={() => void handleVerifyPassword()}
              className="rounded-lg bg-blue-600 px-3 py-1 text-xs font-semibold text-white hover:bg-blue-500 disabled:opacity-50"
            >
              {verifyingPwd ? "验证中..." : "解锁远端目录"}
            </button>
          </div>
        </div>
      )}

      {/* Dual Split File Panes */}
      <div className="grid min-h-0 flex-1 grid-cols-2 divide-x divide-slate-200 dark:divide-slate-800">
        {renderPane("local")}
        {renderPane("remote")}
      </div>

      {/* Bottom Transfer Queue & Logs Dock */}
      <section
        className={`flex shrink-0 flex-col border-t border-slate-200 bg-slate-50/90 dark:border-slate-800 dark:bg-slate-900/95 ${
          dockExpanded ? "h-[168px]" : "h-9"
        }`}
      >
        <div className="flex h-9 shrink-0 items-center justify-between border-b border-slate-200/70 px-3 text-xs dark:border-slate-800">
          <div className="flex items-center gap-4">
            <button
              type="button"
              onClick={() => {
                setDockTab("queue");
                setDockExpanded(true);
              }}
              className={`relative flex h-9 items-center gap-1.5 font-medium transition ${
                dockTab === "queue"
                  ? "text-blue-600 dark:text-sky-400"
                  : "text-slate-500 hover:text-slate-800 dark:text-slate-400"
              }`}
            >
              传输列表
              {runningCount > 0 ? (
                <span className="rounded-full bg-blue-600 px-1.5 py-0.2 text-[10px] font-semibold text-white">
                  {runningCount}
                </span>
              ) : activeOrRecentTasks.length > 0 ? (
                <span className="text-[11px] text-slate-400">({activeOrRecentTasks.length})</span>
              ) : null}
              {dockTab === "queue" && (
                <span className="absolute right-0 bottom-0 left-0 h-0.5 rounded-full bg-blue-600 dark:bg-sky-400" />
              )}
            </button>

            <button
              type="button"
              onClick={() => {
                setDockTab("logs");
                setDockExpanded(true);
              }}
              className={`relative flex h-9 items-center gap-1.5 font-medium transition ${
                dockTab === "logs"
                  ? "text-blue-600 dark:text-sky-400"
                  : "text-slate-500 hover:text-slate-800 dark:text-slate-400"
              }`}
            >
              传输日志
              {logTasks.length > 0 && (
                <span className="text-[11px] text-slate-400">({logTasks.length})</span>
              )}
              {dockTab === "logs" && (
                <span className="absolute right-0 bottom-0 left-0 h-0.5 rounded-full bg-blue-600 dark:bg-sky-400" />
              )}
            </button>
          </div>

          <div className="flex items-center gap-2">
            <span className="hidden items-center gap-1 text-[11px] text-emerald-700 sm:inline-flex dark:text-emerald-400">
              <ShieldCheck className="h-3.5 w-3.5" />
              SHA256 逐块校验 · 无限大小
            </span>
            {logTasks.length > 0 && (
              <button
                type="button"
                onClick={() =>
                  setTasks((prev) => prev.filter((t) => t.status === "queued" || t.status === "running"))
                }
                className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] font-medium text-slate-500 hover:bg-slate-200/70 hover:text-slate-800 dark:text-slate-400 dark:hover:bg-slate-800"
              >
                <Trash2 className="h-3 w-3" />
                清除已完成
              </button>
            )}
            <button
              type="button"
              onClick={() => setDockExpanded((v) => !v)}
              title={dockExpanded ? "收起传输栏" : "展开传输栏"}
              className="rounded-md p-1 text-slate-400 hover:bg-slate-200/70 hover:text-slate-700 dark:hover:bg-slate-800"
            >
              {dockExpanded ? (
                <ChevronDown className="h-3.5 w-3.5" />
              ) : (
                <ChevronUp className="h-3.5 w-3.5" />
              )}
            </button>
          </div>
        </div>

        {dockExpanded && (
          <div className="min-h-0 flex-1 overflow-y-auto px-3 py-1.5">
            {(dockTab === "queue" ? activeOrRecentTasks : logTasks).length === 0 ? (
              <div className="flex h-full items-center justify-center text-xs text-slate-400 dark:text-slate-500">
                {dockTab === "queue"
                  ? "暂无传输任务 · 左侧选文件点「发送 →」发到远端指定目录，右侧选文件点「← 传到本机」拉回本机指定目录"
                  : "暂无已完成的传输记录"}
              </div>
            ) : (
              <div className="space-y-1.5">
                {(dockTab === "queue" ? activeOrRecentTasks : logTasks).map((task) => {
                  const pct =
                    task.status === "done"
                      ? 100
                      : task.totalBytes > 0
                        ? Math.min(100, Math.round((task.sentBytes / task.totalBytes) * 100))
                        : task.status === "running"
                          ? 18
                          : 0;
                  return (
                    <div
                      key={task.id}
                      className="flex items-center justify-between gap-3 rounded-lg border border-slate-200/80 bg-white px-2.5 py-1.5 text-xs dark:border-slate-800 dark:bg-slate-950"
                    >
                      <div className="flex min-w-0 flex-1 items-center gap-2">
                        {task.status === "done" ? (
                          <CheckCircle2 className="h-4 w-4 shrink-0 text-emerald-500" />
                        ) : task.status === "error" ? (
                          <XCircle className="h-4 w-4 shrink-0 text-rose-500" />
                        ) : task.status === "running" ? (
                          <RefreshCw className="h-3.5 w-3.5 shrink-0 animate-spin text-blue-500" />
                        ) : (
                          <Clock className="h-3.5 w-3.5 shrink-0 text-slate-400" />
                        )}

                        <span
                          className={`shrink-0 rounded px-1.5 py-0.5 text-[10px] font-semibold ${
                            task.direction === "upload"
                              ? "bg-blue-50 text-blue-700 dark:bg-blue-500/15 dark:text-sky-300"
                              : "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300"
                          }`}
                        >
                          {task.direction === "upload" ? "本地 → 远端" : "远端 → 本地"}
                        </span>

                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-2">
                            <span className="truncate font-medium" title={task.name}>
                              {task.isFolder ? `📁 ${task.name}` : task.name}
                            </span>
                            <span
                              className="truncate font-mono text-[10px] text-slate-400"
                              title={task.savedPath || task.targetDir}
                            >
                              → {task.targetDir}
                            </span>
                          </div>
                          <div className="mt-0.5 flex items-center gap-2 text-[10px]">
                            <span
                              className={
                                task.status === "error"
                                  ? "truncate text-rose-600 dark:text-rose-400"
                                  : "truncate text-slate-500 dark:text-slate-400"
                              }
                            >
                              {stageLabel(task)}
                            </span>
                            {task.totalBytes > 0 && (
                              <span className="shrink-0 font-mono text-slate-400">
                                {task.status === "done"
                                  ? formatBytes(task.totalBytes)
                                  : `${formatBytes(task.sentBytes)} / ${formatBytes(task.totalBytes)}`}
                              </span>
                            )}
                          </div>
                        </div>
                      </div>

                      <div className="flex shrink-0 items-center gap-2">
                        {task.status === "running" && (
                          <div className="flex w-28 items-center gap-1.5">
                            <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-slate-200 dark:bg-slate-800">
                              <div
                                className={`h-full rounded-full transition-all duration-150 ${
                                  task.direction === "upload" ? "bg-blue-600" : "bg-emerald-500"
                                }`}
                                style={{ width: `${pct}%` }}
                              />
                            </div>
                            <span className="w-8 text-right font-mono text-[10px] text-slate-500">
                              {pct}%
                            </span>
                          </div>
                        )}
                        {task.status === "done" &&
                          task.direction === "download" &&
                          task.savedPath && (
                            <button
                              type="button"
                              onClick={() => void revealFileInExplorer(task.savedPath!).catch(() => {})}
                              className="inline-flex items-center gap-1 rounded-md border border-slate-200 bg-slate-50 px-2 py-0.5 text-[11px] font-medium text-slate-600 hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300"
                            >
                              <FolderOpen className="h-3 w-3" />
                              打开
                            </button>
                          )}
                        <span className="font-mono text-[10px] text-slate-400">
                          {task.timestamp}
                        </span>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        )}
      </section>
    </div>
  );
}
