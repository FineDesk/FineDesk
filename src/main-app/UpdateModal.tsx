import {
  AlertTriangle,
  ArrowDownToLine,
  CheckCircle2,
  ExternalLink,
  FolderOpen,
  PackageCheck,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  X,
  XCircle,
} from "lucide-react";

export type UpdateStage =
  | "idle"
  | "checking"
  | "up_to_date"
  | "available"
  | "downloading"
  | "verifying"
  | "ready_to_install"
  | "installing"
  | "error";

export interface UpdatePackageSpec {
  installer_url: string;
  mirror_urls: string[];
  sha256: string;
  size_bytes: number;
  installer_kind: "nsis_exe" | "msi" | "portable_zip" | string;
  silent_args: string[];
  file_name?: string | null;
}

export interface UpdateStateSnapshot {
  stage: UpdateStage;
  current_version: string;
  latest_version: string | null;
  update_available: boolean;
  mandatory: boolean;
  source: "github_release" | "accelerated_manifest" | string | null;
  release_url: string;
  release_notes: string | null;
  published_at: string | null;
  package: UpdatePackageSpec | null;
  is_portable: boolean;
  requires_service_stop: boolean;
  one_click_supported: boolean;
  downloaded_bytes: number;
  total_bytes: number | null;
  verified_installer_path: string | null;
  verified_sha256: string | null;
  detail: string;
  error: string | null;
  badge_visible: boolean;
  popup_visible: boolean;
  dismissed_version: string | null;
  checked_at_unix: number | null;
}

export type InstallExecutionMode =
  | "direct_silent_exit"
  | "elevated_service_update_exit"
  | "portable_staged_manual_replace";

export interface InstallExecutionOutcome {
  mode: InstallExecutionMode;
  should_exit_app: boolean;
  staging_path: string | null;
  message: string;
}

export interface UpdateModalProps {
  state: UpdateStateSnapshot;
  busy?: boolean;
  stagingPath?: string | null;
  onCheckAgain: () => void | Promise<void>;
  onDownloadAndInstall: () => void | Promise<void>;
  onInstallReady: () => void | Promise<void>;
  onDismissPush: (version?: string | null) => void | Promise<void>;
  onOpenReleasePage: (url: string) => void | Promise<void>;
  onRevealStaging?: (path: string) => void | Promise<void>;
  onClose: () => void;
}

function formatBytesMb(bytes: number | null | undefined): string {
  if (!bytes || bytes <= 0) return "未知大小";
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function shortSha256(sha: string | null | undefined): string {
  if (!sha) return "";
  const clean = sha.trim();
  if (clean.length <= 20) return clean;
  return `${clean.slice(0, 12)}…${clean.slice(-10)}`;
}

function sourceLabel(source: string | null): string {
  if (source === "accelerated_manifest") return "国内加速清单 (finedesk.cc)";
  if (source === "github_release") return "GitHub Releases 官方源";
  return "官方更新通道";
}

export function UpdateBadge({
  state,
  onClick,
}: {
  state: UpdateStateSnapshot;
  onClick: () => void;
}) {
  if (!state.badge_visible || !state.update_available) {
    return null;
  }

  const pct =
    state.total_bytes && state.total_bytes > 0
      ? Math.min(100, Math.round((state.downloaded_bytes / state.total_bytes) * 100))
      : null;

  return (
    <button
      type="button"
      onClick={onClick}
      className="inline-flex items-center gap-1.5 rounded-full border border-blue-200 bg-blue-50 px-2.5 py-1 text-[11px] font-semibold text-blue-700 transition hover:bg-blue-100 dark:border-blue-500/40 dark:bg-blue-500/15 dark:text-sky-300 dark:hover:bg-blue-500/25"
      title={state.detail}
    >
      <span className="h-1.5 w-1.5 rounded-full bg-blue-500 animate-pulse" />
      {state.stage === "downloading"
        ? `更新下载中${pct !== null ? ` ${pct}%` : ""}`
        : state.stage === "verifying"
          ? "正在校验更新…"
          : state.stage === "ready_to_install"
            ? `v${state.latest_version ?? ""} 已就绪`
            : `新版本 v${state.latest_version ?? ""}`}
    </button>
  );
}

export function UpdateModal({
  state,
  busy = false,
  stagingPath = null,
  onCheckAgain,
  onDownloadAndInstall,
  onInstallReady,
  onDismissPush,
  onOpenReleasePage,
  onRevealStaging,
  onClose,
}: UpdateModalProps) {
  const isLockedStage =
    busy ||
    state.stage === "checking" ||
    state.stage === "downloading" ||
    state.stage === "verifying" ||
    state.stage === "installing";

  const progressPercent =
    state.total_bytes && state.total_bytes > 0
      ? Math.min(100, Math.round((state.downloaded_bytes / state.total_bytes) * 100))
      : null;

  const canClose =
    state.stage !== "installing" && !(state.mandatory && state.stage === "downloading");

  const handleCloseAction = () => {
    if (!canClose) return;
    if (state.update_available && state.stage === "available" && !state.mandatory) {
      void onDismissPush(state.latest_version);
    } else {
      onClose();
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/35 p-4 backdrop-blur-xs">
      <div className="w-full max-w-lg rounded-2xl border border-slate-200 bg-white p-5 shadow-xl dark:border-slate-800 dark:bg-slate-900">
        {/* Header */}
        <div className="mb-3.5 flex items-center justify-between gap-3">
          <div className="flex items-center gap-2.5">
            <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-blue-50 text-blue-600 dark:bg-blue-500/15 dark:text-sky-400">
              <Sparkles className="h-4 w-4" />
            </div>
            <div>
              <div className="flex items-center gap-2">
                <h2 className="text-base font-semibold text-slate-900 dark:text-white">
                  {state.update_available && state.latest_version
                    ? `发现 FineDesk 新版本 v${state.latest_version}`
                    : "FineDesk 版本更新"}
                </h2>
                {state.mandatory && state.update_available && (
                  <span className="rounded-md bg-rose-100 px-1.5 py-0.5 text-[10px] font-semibold text-rose-700 dark:bg-rose-500/20 dark:text-rose-300">
                    建议升级
                  </span>
                )}
              </div>
              <p className="text-[11px] text-slate-500 dark:text-slate-400">
                当前版本 v{state.current_version}
                {state.source ? ` · ${sourceLabel(state.source)}` : ""}
              </p>
            </div>
          </div>

          {canClose && (
            <button
              type="button"
              onClick={handleCloseAction}
              className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800"
              aria-label="关闭更新弹窗"
            >
              <X className="h-4 w-4" />
            </button>
          )}
        </div>

        {/* Checking */}
        {state.stage === "checking" && (
          <div className="flex items-center gap-3 rounded-xl border border-slate-200 bg-slate-50 p-4 text-xs text-slate-700 dark:border-slate-800 dark:bg-slate-800/60 dark:text-slate-200">
            <RefreshCw className="h-4 w-4 shrink-0 animate-spin text-blue-500" />
            <div>
              <div className="font-medium">正在检查最新版本…</div>
              <div className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
                优先检查 GitHub Releases，不可达时自动回退至国内加速清单（零遥测）
              </div>
            </div>
          </div>
        )}

        {/* Up To Date / Idle */}
        {(state.stage === "up_to_date" || state.stage === "idle") && (
          <div className="space-y-3">
            <div className="flex items-center gap-3 rounded-xl border border-emerald-200 bg-emerald-50/80 p-4 text-xs dark:border-emerald-500/30 dark:bg-emerald-500/10">
              <CheckCircle2 className="h-5 w-5 shrink-0 text-emerald-600 dark:text-emerald-400" />
              <div>
                <div className="font-semibold text-emerald-900 dark:text-emerald-200">
                  当前已是最新版本 v{state.current_version}
                </div>
                <div className="mt-0.5 text-[11px] text-emerald-700/90 dark:text-emerald-300/80">
                  {state.detail}
                </div>
              </div>
            </div>
            <div className="flex items-center justify-end gap-2">
              <button
                type="button"
                onClick={() => void onCheckAgain()}
                disabled={isLockedStage}
                className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 px-3.5 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 dark:border-slate-700 dark:text-slate-200 dark:hover:bg-slate-800"
              >
                <RefreshCw className="h-3.5 w-3.5" />
                重新检查
              </button>
              <button
                type="button"
                onClick={onClose}
                className="rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-500"
              >
                完成
              </button>
            </div>
          </div>
        )}

        {/* Available */}
        {state.stage === "available" && (
          <div className="space-y-3.5">
            {state.release_notes && (
              <div className="max-h-36 overflow-y-auto rounded-xl border border-slate-200 bg-slate-50 p-3 text-xs leading-relaxed text-slate-700 whitespace-pre-wrap dark:border-slate-800 dark:bg-slate-800/60 dark:text-slate-200">
                {state.release_notes}
              </div>
            )}

            {state.package && (
              <div className="rounded-xl border border-slate-200 bg-slate-50/70 px-3.5 py-2.5 text-[11px] text-slate-600 dark:border-slate-800 dark:bg-slate-800/40 dark:text-slate-300">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-1.5 font-medium text-slate-800 dark:text-slate-100">
                    <ShieldCheck className="h-3.5 w-3.5 text-emerald-500" />
                    SHA-256 完整性校验已就绪
                  </span>
                  <span className="font-mono text-slate-500 dark:text-slate-400">
                    {formatBytesMb(state.package.size_bytes)} · {state.package.installer_kind}
                  </span>
                </div>
                <div className="mt-1 truncate font-mono text-[10px] text-slate-500 dark:text-slate-400">
                  SHA-256: {shortSha256(state.package.sha256)}
                </div>
              </div>
            )}

            {state.requires_service_stop && state.one_click_supported && (
              <div className="flex items-start gap-2 rounded-xl border border-blue-200 bg-blue-50/70 px-3 py-2 text-[11px] text-blue-800 dark:border-blue-500/30 dark:bg-blue-500/10 dark:text-sky-200">
                <ShieldCheck className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                <span>
                  检测到本机已安装锁屏守护服务（FineDeskService），更新时会触发管理员授权以安全停止并在升级后自动重启守护服务。
                </span>
              </div>
            )}

            {!state.one_click_supported && (
              <div className="flex items-start gap-2 rounded-xl border border-amber-200 bg-amber-50/80 px-3 py-2.5 text-[11px] text-amber-800 dark:border-amber-500/30 dark:bg-amber-500/10 dark:text-amber-200">
                <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0 text-amber-500" />
                <div>
                  {state.is_portable ? (
                    <span>
                      当前为便携免安装模式（<code>.portable</code>），已安全拦截覆盖系统的静默安装器。请前往发布页下载最新便携版压缩包替换。
                    </span>
                  ) : (
                    <span>
                      该版本暂未提供完整的 64 位 SHA-256 校验摘要，出于安全策略已禁用一键自动安装；你可以前往官方发布页手动核验并下载。
                    </span>
                  )}
                </div>
              </div>
            )}

            <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => void onOpenReleasePage(state.release_url)}
                  className="inline-flex items-center gap-1 rounded-xl border border-slate-200 px-3 py-2 text-xs font-medium text-slate-600 hover:bg-slate-50 dark:border-slate-700 dark:text-slate-300 dark:hover:bg-slate-800"
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  发布详情
                </button>
                {!state.mandatory && (
                  <button
                    type="button"
                    onClick={() => void onDismissPush(state.latest_version)}
                    disabled={isLockedStage}
                    className="rounded-xl px-3 py-2 text-xs font-medium text-slate-500 hover:bg-slate-100 disabled:opacity-50 dark:text-slate-400 dark:hover:bg-slate-800"
                  >
                    暂不更新
                  </button>
                )}
              </div>

              {state.one_click_supported ? (
                <button
                  type="button"
                  onClick={() => void onDownloadAndInstall()}
                  disabled={isLockedStage}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-500 disabled:opacity-50"
                >
                  <ArrowDownToLine className="h-3.5 w-3.5" />
                  立即下载并一键更新
                </button>
              ) : (
                <button
                  type="button"
                  onClick={() => void onOpenReleasePage(state.release_url)}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-500"
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  前往下载页面
                </button>
              )}
            </div>
          </div>
        )}

        {/* Downloading / Verifying */}
        {(state.stage === "downloading" || state.stage === "verifying") && (
          <div className="space-y-3.5">
            <div className="rounded-xl border border-slate-200 bg-slate-50 p-4 dark:border-slate-800 dark:bg-slate-800/60">
              <div className="flex items-center justify-between text-xs font-medium text-slate-800 dark:text-slate-100">
                <span className="inline-flex items-center gap-2">
                  {state.stage === "verifying" ? (
                    <ShieldCheck className="h-4 w-4 animate-pulse text-emerald-500" />
                  ) : (
                    <RefreshCw className="h-4 w-4 animate-spin text-blue-500" />
                  )}
                  {state.stage === "verifying"
                    ? "正在校验安装包 SHA-256 完整性…"
                    : "正在流式下载官方安装包…"}
                </span>
                <span className="font-mono text-[11px] text-slate-500 dark:text-slate-400">
                  {progressPercent !== null ? `${progressPercent}%` : formatBytesMb(state.downloaded_bytes)}
                </span>
              </div>

              <div className="mt-2.5 h-2 w-full overflow-hidden rounded-full bg-slate-200 dark:bg-slate-700">
                <div
                  className={`h-full rounded-full transition-all duration-200 ${
                    state.stage === "verifying" ? "bg-emerald-500" : "bg-blue-600"
                  }`}
                  style={{ width: `${progressPercent ?? 100}%` }}
                />
              </div>

              <div className="mt-2 flex items-center justify-between font-mono text-[11px] text-slate-500 dark:text-slate-400">
                <span>
                  {formatBytesMb(state.downloaded_bytes)}
                  {state.total_bytes ? ` / ${formatBytesMb(state.total_bytes)}` : ""}
                </span>
                {state.package?.sha256 && (
                  <span>期望 SHA-256: {shortSha256(state.package.sha256)}</span>
                )}
              </div>
            </div>
          </div>
        )}

        {/* Ready To Install */}
        {state.stage === "ready_to_install" && (
          <div className="space-y-3.5">
            <div className="rounded-xl border border-emerald-200 bg-emerald-50/85 p-3.5 text-xs dark:border-emerald-500/30 dark:bg-emerald-500/10">
              <div className="flex items-center gap-2 font-semibold text-emerald-800 dark:text-emerald-200">
                <PackageCheck className="h-4 w-4 shrink-0" />
                {stagingPath ? "便携版更新包已校验并解压就绪" : "安装包已下载并通过 SHA-256 完整性校验"}
              </div>
              {state.verified_sha256 && (
                <div className="mt-1.5 font-mono text-[10px] text-emerald-700/90 dark:text-emerald-300/80">
                  已核验 SHA-256: {shortSha256(state.verified_sha256)}
                </div>
              )}
              {(stagingPath || state.verified_installer_path) && (
                <div className="mt-1 truncate font-mono text-[10px] text-slate-600 dark:text-slate-300">
                  {stagingPath ?? state.verified_installer_path}
                </div>
              )}
            </div>

            <div className="flex justify-end gap-2">
              {stagingPath && onRevealStaging ? (
                <button
                  type="button"
                  onClick={() => void onRevealStaging(stagingPath)}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-500"
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  打开更新暂存目录
                </button>
              ) : (
                <button
                  type="button"
                  onClick={() => void onInstallReady()}
                  disabled={isLockedStage}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-500 disabled:opacity-50"
                >
                  <ArrowDownToLine className="h-3.5 w-3.5" />
                  立即安装并重启
                </button>
              )}
            </div>
          </div>
        )}

        {/* Installing */}
        {state.stage === "installing" && (
          <div className="flex items-center gap-3 rounded-xl border border-blue-200 bg-blue-50/80 p-4 text-xs text-blue-900 dark:border-blue-500/30 dark:bg-blue-500/10 dark:text-sky-200">
            <RefreshCw className="h-4 w-4 shrink-0 animate-spin text-blue-600 dark:text-sky-400" />
            <div>
              <div className="font-semibold">正在执行安全升级…</div>
              <div className="mt-0.5 text-[11px] opacity-85">{state.detail}</div>
            </div>
          </div>
        )}

        {/* Error */}
        {state.stage === "error" && (
          <div className="space-y-3.5">
            <div className="rounded-xl border border-rose-200 bg-rose-50/90 p-3.5 text-xs text-rose-800 dark:border-rose-500/30 dark:bg-rose-500/10 dark:text-rose-200">
              <div className="flex items-center gap-2 font-semibold">
                {state.error?.includes("SHA-256") || state.detail.includes("SHA-256") ? (
                  <ShieldAlert className="h-4 w-4 shrink-0 text-rose-500" />
                ) : (
                  <XCircle className="h-4 w-4 shrink-0 text-rose-500" />
                )}
                更新未能完成（已安全中止安装）
              </div>
              <p className="mt-1.5 leading-relaxed whitespace-pre-wrap">
                {state.error ?? state.detail}
              </p>
            </div>

            <div className="flex flex-wrap items-center justify-end gap-2">
              <button
                type="button"
                onClick={() => void onOpenReleasePage("https://finedesk.cc/#download")}
                className="inline-flex items-center gap-1 rounded-xl border border-slate-200 px-3 py-2 text-xs font-medium text-slate-600 hover:bg-slate-50 dark:border-slate-700 dark:text-slate-300 dark:hover:bg-slate-800"
              >
                <ExternalLink className="h-3.5 w-3.5" />
                官网手动下载
              </button>
              {state.one_click_supported && state.package ? (
                <button
                  type="button"
                  onClick={() => void onDownloadAndInstall()}
                  disabled={isLockedStage}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-500 disabled:opacity-50"
                >
                  <RefreshCw className="h-3.5 w-3.5" />
                  重试下载校验
                </button>
              ) : (
                <button
                  type="button"
                  onClick={() => void onCheckAgain()}
                  disabled={isLockedStage}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-500 disabled:opacity-50"
                >
                  <RefreshCw className="h-3.5 w-3.5" />
                  重新检查更新
                </button>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

export default UpdateModal;
