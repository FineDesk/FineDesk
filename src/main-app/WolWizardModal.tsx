import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  Copy,
  KeyRound,
  Network,
  Plus,
  Power,
  Radio,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Trash2,
  X,
  XCircle,
} from "lucide-react";

export type WolChannelRole =
  | "controller_only"
  | "helper_only"
  | "helper_and_controller";

export type WolStepStatus = "pass" | "warn" | "fail";

export interface WolReadinessStep {
  id: string;
  title: string;
  status: WolStepStatus;
  summary: string;
  detail: string;
  action_hint: string | null;
  can_autofix_fast_startup: boolean;
}

export interface WolReadinessReport {
  overall_status: WolStepStatus;
  primary_mac: string | null;
  primary_ipv4: string | null;
  primary_subnet_mask: string | null;
  primary_broadcast_ip: string | null;
  adapter_name: string | null;
  fast_startup_enabled: boolean | null;
  steps: WolReadinessStep[];
}

export interface WolChannelView {
  channel_id: string;
  label: string;
  has_secret: boolean;
  relay_url: string | null;
  role: WolChannelRole;
  lan_subnet_cidr: string | null;
  helper_target_macs: string[];
}

export interface WolConfigView {
  helper_enabled: boolean;
  helper_poll_interval_secs: number;
  channels: WolChannelView[];
  local_macs: string[];
  local_lan_ips: string[];
}

export interface WolChannelUpsert {
  channel_id: string;
  label: string;
  secret?: string | null;
  relay_url?: string | null;
  role: WolChannelRole;
  lan_subnet_cidr?: string | null;
  helper_target_macs: string[];
}

export interface CreateWolInviteResult {
  channel_id: string;
  invite_code: string;
  relay_url: string | null;
  target_macs: string[];
  config: WolConfigView;
}

export interface ImportWolInviteResult {
  channel_id: string;
  label: string;
  relay_url: string | null;
  target_macs: string[];
  config: WolConfigView;
}

export interface WolSelfTestResult {
  verified_102_bytes: boolean;
  received_port: number;
  target_mac: string;
  detail: string;
}

export interface WolWizardModalProps {
  onShowToast?: (text: string, isError?: boolean) => void;
  onClose: () => void;
  initialTab?: "readiness" | "channels";
}

function roleLabel(role: WolChannelRole): string {
  switch (role) {
    case "controller_only":
      return "主控端（仅发送唤醒）";
    case "helper_only":
      return "局域网助手（仅代唤醒）";
    case "helper_and_controller":
      return "双向（发送 + 代唤醒指定 MAC）";
  }
}

function statusBadge(status: WolStepStatus) {
  if (status === "pass") {
    return (
      <span className="inline-flex items-center gap-1 rounded-full bg-emerald-50 px-2 py-0.5 text-[11px] font-medium text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
        <CheckCircle2 className="h-3 w-3" />
        已就绪
      </span>
    );
  }
  if (status === "warn") {
    return (
      <span className="inline-flex items-center gap-1 rounded-full bg-amber-50 px-2 py-0.5 text-[11px] font-medium text-amber-700 dark:bg-amber-500/15 dark:text-amber-300">
        <AlertTriangle className="h-3 w-3" />
        需注意
      </span>
    );
  }
  return (
    <span className="inline-flex items-center gap-1 rounded-full bg-rose-50 px-2 py-0.5 text-[11px] font-medium text-rose-700 dark:bg-rose-500/15 dark:text-rose-300">
      <XCircle className="h-3 w-3" />
      未通过
    </span>
  );
}

function parseMacTokens(raw: string): string[] {
  return raw
    .split(/[\s,;，；\n]+/)
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

export function WolWizardModal({
  onShowToast,
  onClose,
  initialTab = "readiness",
}: WolWizardModalProps) {
  const [tab, setTab] = useState<"readiness" | "channels">(initialTab);
  const [report, setReport] = useState<WolReadinessReport | null>(null);
  const [config, setConfig] = useState<WolConfigView | null>(null);
  const [loadingWizard, setLoadingWizard] = useState(false);
  const [fixingFastBoot, setFixingFastBoot] = useState(false);
  const [testingPacket, setTestingPacket] = useState(false);
  const [selfTestRes, setSelfTestRes] = useState<WolSelfTestResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Helper global settings
  const [helperEnabled, setHelperEnabled] = useState(false);
  const [pollIntervalSecs, setPollIntervalSecs] = useState(20);
  const [savingConfig, setSavingConfig] = useState(false);

  // Create invite state
  const [inviteLabel, setInviteLabel] = useState("我的局域网唤醒通道");
  const [inviteMacsInput, setInviteMacsInput] = useState("");
  const [inviteRole, setInviteRole] = useState<WolChannelRole>(
    "helper_and_controller",
  );
  const [creatingInvite, setCreatingInvite] = useState(false);
  const [generatedInviteCode, setGeneratedInviteCode] = useState<string | null>(
    null,
  );
  const [copiedInvite, setCopiedInvite] = useState(false);

  // Import invite state
  const [importCode, setImportCode] = useState("");
  const [importRole, setImportRole] =
    useState<WolChannelRole>("controller_only");
  const [importTargetMacs, setImportTargetMacs] = useState("");
  const [importSubnetCidr, setImportSubnetCidr] = useState("");
  const [importing, setImporting] = useState(false);

  // Inline target MAC edit state per channel
  const [editingMacs, setEditingMacs] = useState<Record<string, string>>({});

  const notify = (msg: string, isErr = false) => {
    if (onShowToast) {
      onShowToast(msg, isErr);
    }
  };

  const applyConfigState = (cfg: WolConfigView) => {
    setConfig(cfg);
    setHelperEnabled(cfg.helper_enabled);
    setPollIntervalSecs(cfg.helper_poll_interval_secs || 20);
    const macDrafts: Record<string, string> = {};
    for (const ch of cfg.channels) {
      macDrafts[ch.channel_id] = ch.helper_target_macs.join(", ");
    }
    setEditingMacs(macDrafts);
  };

  const refreshAll = async () => {
    setError(null);
    setLoadingWizard(true);
    try {
      const [wiz, cfg] = await Promise.all([
        invoke<WolReadinessReport>("run_wol_readiness_wizard"),
        invoke<WolConfigView>("get_wol_config"),
      ]);
      setReport(wiz);
      applyConfigState(cfg);
      if (wiz.primary_mac && !inviteMacsInput.trim()) {
        setInviteMacsInput(wiz.primary_mac);
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setLoadingWizard(false);
    }
  };

  useEffect(() => {
    void refreshAll();
  }, []);

  const handleDisableFastStartup = async () => {
    setError(null);
    setFixingFastBoot(true);
    try {
      const updated = await invoke<WolReadinessReport>(
        "disable_windows_fast_startup",
      );
      setReport(updated);
      notify("已关闭 Windows 快速启动（HiberbootEnabled = 0）");
    } catch (err) {
      const msg = String(err);
      setError(msg);
      notify(msg, true);
    } finally {
      setFixingFastBoot(false);
    }
  };

  const handleSelfTestPacket = async () => {
    const mac =
      report?.primary_mac ??
      config?.local_macs?.[0] ??
      "02:00:00:AA:BB:CC";
    setError(null);
    setTestingPacket(true);
    try {
      const res = await invoke<WolSelfTestResult>(
        "test_wol_local_magic_packet",
        {
          macAddress: mac,
          port: null,
        },
      );
      setSelfTestRes(res);
      notify(`本地 102 字节 Magic Packet 自检通过（${res.target_mac}）`);
    } catch (err) {
      const msg = String(err);
      setError(msg);
      notify(msg, true);
    } finally {
      setTestingPacket(false);
    }
  };

  const handleCreateInvite = async () => {
    setError(null);
    setCreatingInvite(true);
    setCopiedInvite(false);
    try {
      const targetMacs = parseMacTokens(inviteMacsInput);
      const res = await invoke<CreateWolInviteResult>(
        "create_wol_channel_invite",
        {
          label: inviteLabel.trim() || "我的局域网唤醒通道",
          targetMacs,
          relayUrlOverride: null,
          role: inviteRole,
        },
      );
      setGeneratedInviteCode(res.invite_code);
      applyConfigState(res.config);
      notify("已生成加密 WoL 通道口令（FD-WOL:...）");
    } catch (err) {
      setError(String(err));
    } finally {
      setCreatingInvite(false);
    }
  };

  const handleCopyInvite = async () => {
    if (!generatedInviteCode) return;
    try {
      await navigator.clipboard.writeText(generatedInviteCode);
      setCopiedInvite(true);
      notify("已复制 FD-WOL 通道口令");
      window.setTimeout(() => setCopiedInvite(false), 1800);
    } catch {
      setError("复制到剪贴板失败，请手动全选复制上方口令。");
    }
  };

  const handleImportInvite = async () => {
    if (!importCode.trim()) {
      setError("请粘贴对方或另一台设备导出的 FD-WOL:... 通道口令（或 8 位短码）");
      return;
    }
    setError(null);
    setImporting(true);
    try {
      const extraMacs = parseMacTokens(importTargetMacs);
      const res = await invoke<ImportWolInviteResult>(
        "import_wol_channel_invite",
        {
          rawInvite: importCode.trim(),
          role: importRole,
          helperTargetMacs: extraMacs.length > 0 ? extraMacs : null,
          lanSubnetCidr: importSubnetCidr.trim() || null,
        },
      );
      applyConfigState(res.config);
      setImportCode("");
      setImportTargetMacs("");
      setImportSubnetCidr("");
      notify(`已导入 WoL 通道「${res.label}」`);
    } catch (err) {
      setError(String(err));
    } finally {
      setImporting(false);
    }
  };

  const persistChannels = async (
    nextHelperEnabled: boolean,
    nextInterval: number,
    nextChannels: WolChannelView[],
  ) => {
    setError(null);
    setSavingConfig(true);
    try {
      const payload: WolChannelUpsert[] = nextChannels.map((ch) => ({
        channel_id: ch.channel_id,
        label: ch.label,
        secret: null,
        relay_url: ch.relay_url,
        role: ch.role,
        lan_subnet_cidr: ch.lan_subnet_cidr,
        helper_target_macs: parseMacTokens(
          editingMacs[ch.channel_id] ?? ch.helper_target_macs.join(", "),
        ),
      }));
      const saved = await invoke<WolConfigView>("save_wol_config", {
        helperEnabled: nextHelperEnabled,
        helperPollIntervalSecs: nextInterval,
        channels: payload,
      });
      applyConfigState(saved);
      notify("已保存 WoL 跨网代唤醒配置");
    } catch (err) {
      setError(String(err));
    } finally {
      setSavingConfig(false);
    }
  };

  const handleSaveGlobalHelper = async () => {
    if (!config) return;
    await persistChannels(helperEnabled, pollIntervalSecs, config.channels);
  };

  const handleRoleChange = async (
    channelId: string,
    newRole: WolChannelRole,
  ) => {
    if (!config) return;
    const nextChannels = config.channels.map((ch) =>
      ch.channel_id === channelId ? { ...ch, role: newRole } : ch,
    );
    await persistChannels(helperEnabled, pollIntervalSecs, nextChannels);
  };

  const handleDeleteChannel = async (channelId: string) => {
    if (!config) return;
    const nextChannels = config.channels.filter(
      (ch) => ch.channel_id !== channelId,
    );
    await persistChannels(helperEnabled, pollIntervalSecs, nextChannels);
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4 backdrop-blur-xs">
      <div className="flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-2xl border border-slate-200 bg-white shadow-xl dark:border-slate-800 dark:bg-slate-900">
        {/* Header */}
        <div className="flex items-center justify-between border-b border-slate-200 px-5 py-4 dark:border-slate-800">
          <div className="flex items-center gap-2.5">
            <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-blue-50 text-blue-600 dark:bg-blue-500/15 dark:text-blue-400">
              <Power className="h-4.5 w-4.5" />
            </div>
            <div>
              <h2 className="text-base font-semibold text-slate-900 dark:text-white">
                远程遥控开机（WoL）向导与跨网代唤醒
              </h2>
              <p className="text-xs text-slate-500 dark:text-slate-400">
                检测 BIOS/网卡唤醒就绪状态，并配置同局域网在线节点代理跨网开机
              </p>
            </div>
          </div>
          <button
            onClick={onClose}
            className="rounded-lg p-1.5 text-slate-400 transition hover:bg-slate-100 hover:text-slate-700 dark:hover:bg-slate-800 dark:hover:text-slate-200"
            title="关闭"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Tabs */}
        <div className="flex gap-2 border-b border-slate-200 bg-slate-50/70 px-5 py-2.5 dark:border-slate-800 dark:bg-slate-950/40">
          <button
            onClick={() => setTab("readiness")}
            className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition ${
              tab === "readiness"
                ? "bg-blue-600 text-white shadow-xs"
                : "text-slate-600 hover:bg-slate-200/70 dark:text-slate-300 dark:hover:bg-slate-800"
            }`}
          >
            <ShieldCheck className="h-3.5 w-3.5" />
            BIOS / 网卡检测向导
          </button>
          <button
            onClick={() => setTab("channels")}
            className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition ${
              tab === "channels"
                ? "bg-blue-600 text-white shadow-xs"
                : "text-slate-600 hover:bg-slate-200/70 dark:text-slate-300 dark:hover:bg-slate-800"
            }`}
          >
            <Radio className="h-3.5 w-3.5" />
            跨网代唤醒通道（{config?.channels.length ?? 0}）
          </button>
        </div>

        {/* Body */}
        <div className="flex-1 space-y-4 overflow-y-auto p-5">
          {error && (
            <div className="rounded-xl border border-rose-200 bg-rose-50 px-3.5 py-2.5 text-xs text-rose-700 dark:border-rose-500/30 dark:bg-rose-500/10 dark:text-rose-300">
              {error}
            </div>
          )}

          {tab === "readiness" && (
            <div className="space-y-4">
              {/* Primary NIC Summary */}
              <div className="rounded-xl border border-slate-200 bg-slate-50/80 p-3.5 dark:border-slate-800 dark:bg-slate-950/60">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <Network className="h-4 w-4 text-blue-600 dark:text-blue-400" />
                    <span className="text-xs font-semibold text-slate-800 dark:text-slate-100">
                      本机主物理网卡信息
                    </span>
                    {report && statusBadge(report.overall_status)}
                  </div>
                  <div className="flex items-center gap-2">
                    <button
                      disabled={testingPacket}
                      onClick={() => void handleSelfTestPacket()}
                      className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 transition hover:bg-slate-100 disabled:opacity-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
                    >
                      <Sparkles className="h-3 w-3 text-blue-500" />
                      {testingPacket ? "发包测试中..." : "本地 102B 魔术包自检"}
                    </button>
                    <button
                      disabled={loadingWizard}
                      onClick={() => void refreshAll()}
                      className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 transition hover:bg-slate-100 disabled:opacity-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
                    >
                      <RefreshCw
                        className={`h-3 w-3 ${loadingWizard ? "animate-spin" : ""}`}
                      />
                      重新检测
                    </button>
                  </div>
                </div>

                {report ? (
                  <div className="mt-2.5 grid grid-cols-2 gap-2 text-[11px] sm:grid-cols-4">
                    <div className="rounded-lg bg-white px-2.5 py-1.5 dark:bg-slate-900">
                      <div className="text-slate-400">MAC 地址</div>
                      <div className="font-mono font-semibold text-slate-800 dark:text-slate-100">
                        {report.primary_mac ?? "未检测到"}
                      </div>
                    </div>
                    <div className="rounded-lg bg-white px-2.5 py-1.5 dark:bg-slate-900">
                      <div className="text-slate-400">局域网 IP</div>
                      <div className="font-mono font-semibold text-slate-800 dark:text-slate-100">
                        {report.primary_ipv4 ?? "—"}
                      </div>
                    </div>
                    <div className="rounded-lg bg-white px-2.5 py-1.5 dark:bg-slate-900">
                      <div className="text-slate-400">子网掩码</div>
                      <div className="font-mono font-semibold text-slate-800 dark:text-slate-100">
                        {report.primary_subnet_mask ?? "—"}
                      </div>
                    </div>
                    <div className="rounded-lg bg-white px-2.5 py-1.5 dark:bg-slate-900">
                      <div className="text-slate-400">定向广播地址</div>
                      <div className="font-mono font-semibold text-slate-800 dark:text-slate-100">
                        {report.primary_broadcast_ip ?? "255.255.255.255"}
                      </div>
                    </div>
                  </div>
                ) : (
                  <div className="mt-2 text-xs text-slate-500">
                    正在探测本机物理网卡、注册表与 powercfg 状态...
                  </div>
                )}

                {selfTestRes && (
                  <div className="mt-2.5 rounded-lg border border-emerald-200 bg-emerald-50 px-3 py-2 text-[11px] text-emerald-800 dark:border-emerald-500/30 dark:bg-emerald-500/10 dark:text-emerald-200">
                    ✓ {selfTestRes.detail}
                  </div>
                )}
              </div>

              {/* 4 Wizard Steps */}
              <div className="space-y-2.5">
                {(report?.steps ?? []).map((step) => (
                  <div
                    key={step.id}
                    className="rounded-xl border border-slate-200 p-3.5 dark:border-slate-800"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="text-xs font-semibold text-slate-900 dark:text-white">
                        {step.title}
                      </div>
                      {statusBadge(step.status)}
                    </div>
                    <div className="mt-1 text-xs font-medium text-slate-700 dark:text-slate-200">
                      {step.summary}
                    </div>
                    <p className="mt-1 text-[11px] leading-relaxed text-slate-500 dark:text-slate-400">
                      {step.detail}
                    </p>
                    {step.action_hint && (
                      <div className="mt-2 rounded-lg bg-slate-50 px-2.5 py-2 text-[11px] text-slate-600 dark:bg-slate-800/70 dark:text-slate-300">
                        建议操作：{step.action_hint}
                      </div>
                    )}
                    {step.can_autofix_fast_startup && (
                      <div className="mt-2.5">
                        <button
                          disabled={fixingFastBoot}
                          onClick={() => void handleDisableFastStartup()}
                          className="inline-flex items-center gap-1.5 rounded-lg bg-amber-600 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-amber-700 disabled:opacity-50"
                        >
                          <Power className="h-3.5 w-3.5" />
                          {fixingFastBoot
                            ? "等待管理员授权执行..."
                            : "一键关闭 Windows 快速启动（需 UAC）"}
                        </button>
                      </div>
                    )}
                  </div>
                ))}
              </div>
            </div>
          )}

          {tab === "channels" && (
            <div className="space-y-4">
              {/* Helper Switch & Interval */}
              <div className="rounded-xl border border-slate-200 bg-slate-50/70 p-3.5 dark:border-slate-800 dark:bg-slate-950/50">
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <div>
                    <div className="text-xs font-semibold text-slate-900 dark:text-white">
                      局域网跨网代唤醒助手（Helper）
                    </div>
                    <p className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
                      开启后，本机将按间隔轮询零知识盲信箱（默认 20 秒 = 3 次/分，兼容 Cloudflare 免费版 5 RPM 限流），收到同通道唤醒指令后自动向局域网代发 102 字节 Magic Packet。
                    </p>
                  </div>
                  <label className="inline-flex cursor-pointer items-center gap-2 text-xs font-medium text-slate-800 dark:text-slate-100">
                    <input
                      type="checkbox"
                      checked={helperEnabled}
                      onChange={(e) => setHelperEnabled(e.target.checked)}
                      className="h-4 w-4 rounded border-slate-300 text-blue-600 focus:ring-blue-500"
                    />
                    启用代唤醒轮询
                  </label>
                </div>

                <div className="mt-3 flex flex-wrap items-center justify-between gap-3 border-t border-slate-200/80 pt-3 dark:border-slate-800">
                  <div className="flex items-center gap-2 text-xs">
                    <span className="text-slate-600 dark:text-slate-300">
                      轮询间隔（秒）：
                    </span>
                    <input
                      type="number"
                      min={5}
                      max={120}
                      value={pollIntervalSecs}
                      onChange={(e) =>
                        setPollIntervalSecs(
                          Math.min(120, Math.max(5, Number(e.target.value) || 20)),
                        )
                      }
                      className="w-20 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs font-medium text-slate-900 dark:border-slate-700 dark:bg-slate-900 dark:text-white"
                    />
                    <span className="text-[11px] text-slate-400">
                      建议 20s；自建中继调高 RPM 后可设 5–10s
                    </span>
                  </div>
                  <button
                    disabled={savingConfig || !config}
                    onClick={() => void handleSaveGlobalHelper()}
                    className="rounded-lg bg-blue-600 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-blue-700 disabled:opacity-50"
                  >
                    {savingConfig ? "保存中..." : "保存助手与通道配置"}
                  </button>
                </div>
              </div>

              {/* Create Invite */}
              <div className="rounded-xl border border-slate-200 p-3.5 dark:border-slate-800">
                <div className="flex items-center gap-2 text-xs font-semibold text-slate-900 dark:text-white">
                  <KeyRound className="h-3.5 w-3.5 text-blue-600 dark:text-blue-400" />
                  生成 WoL 通道口令（FD-WOL:...）
                </div>
                <p className="mt-0.5 text-[11px] text-slate-500 dark:text-slate-400">
                  在主电脑或局域网常驻电脑生成口令，再导入到外出携带的笔记本（主控端）与同网段另一台在线设备（助手）。
                </p>

                <div className="mt-2.5 grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                  <input
                    type="text"
                    value={inviteLabel}
                    onChange={(e) => setInviteLabel(e.target.value)}
                    placeholder="通道备注名称（如 家里台式机组）"
                    className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs text-slate-900 dark:border-slate-700 dark:bg-slate-950 dark:text-white"
                  />
                  <select
                    value={inviteRole}
                    onChange={(e) =>
                      setInviteRole(e.target.value as WolChannelRole)
                    }
                    className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs text-slate-900 dark:border-slate-700 dark:bg-slate-950 dark:text-white"
                  >
                    <option value="helper_and_controller">
                      本机角色：双向（发送 + 代唤醒指定 MAC）
                    </option>
                    <option value="helper_only">
                      本机角色：局域网助手（仅代唤醒）
                    </option>
                    <option value="controller_only">
                      本机角色：主控端（仅发送，不轮询）
                    </option>
                  </select>
                </div>

                <div className="mt-2 flex flex-wrap gap-2">
                  <input
                    type="text"
                    value={inviteMacsInput}
                    onChange={(e) => setInviteMacsInput(e.target.value)}
                    placeholder="目标待唤醒设备 MAC（多个用逗号分隔，如 AA:BB:CC:DD:EE:FF）"
                    className="min-w-[220px] flex-1 rounded-lg border border-slate-200 bg-white px-3 py-1.5 font-mono text-xs text-slate-900 dark:border-slate-700 dark:bg-slate-950 dark:text-white"
                  />
                  <button
                    disabled={creatingInvite}
                    onClick={() => void handleCreateInvite()}
                    className="inline-flex items-center gap-1 rounded-lg bg-slate-900 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-slate-800 disabled:opacity-50 dark:bg-blue-600 dark:hover:bg-blue-700"
                  >
                    <Plus className="h-3.5 w-3.5" />
                    {creatingInvite ? "生成中..." : "生成通道口令"}
                  </button>
                </div>

                {generatedInviteCode && (
                  <div className="mt-2.5 rounded-lg border border-blue-200 bg-blue-50/70 p-2.5 dark:border-blue-500/30 dark:bg-blue-500/10">
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-[11px] font-medium text-blue-700 dark:text-blue-300">
                        已生成通道口令（请妥善发给自己其他设备）：
                      </span>
                      <button
                        onClick={() => void handleCopyInvite()}
                        className="inline-flex items-center gap-1 rounded-md bg-white px-2 py-1 text-[11px] font-medium text-blue-700 shadow-2xs hover:bg-blue-50 dark:bg-slate-900 dark:text-blue-300"
                      >
                        {copiedInvite ? (
                          <Check className="h-3 w-3" />
                        ) : (
                          <Copy className="h-3 w-3" />
                        )}
                        {copiedInvite ? "已复制" : "复制口令"}
                      </button>
                    </div>
                    <textarea
                      readOnly
                      rows={2}
                      value={generatedInviteCode}
                      className="mt-1.5 w-full resize-none rounded-md border border-blue-200/80 bg-white p-2 font-mono text-[11px] text-slate-700 dark:border-blue-500/20 dark:bg-slate-950 dark:text-slate-200"
                    />
                  </div>
                )}
              </div>

              {/* Import Invite */}
              <div className="rounded-xl border border-slate-200 p-3.5 dark:border-slate-800">
                <div className="text-xs font-semibold text-slate-900 dark:text-white">
                  导入 WoL 通道口令（FD-WOL:... 或 8 位短码）
                </div>
                <textarea
                  rows={2}
                  value={importCode}
                  onChange={(e) => setImportCode(e.target.value)}
                  placeholder="粘贴 FD-WOL:... 通道口令"
                  className="mt-2 w-full resize-none rounded-lg border border-slate-200 bg-white p-2.5 font-mono text-xs text-slate-900 dark:border-slate-700 dark:bg-slate-950 dark:text-white"
                />
                <div className="mt-2 grid grid-cols-1 gap-2 sm:grid-cols-3">
                  <select
                    value={importRole}
                    onChange={(e) =>
                      setImportRole(e.target.value as WolChannelRole)
                    }
                    className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs text-slate-900 dark:border-slate-700 dark:bg-slate-950 dark:text-white"
                  >
                    <option value="controller_only">
                      主控端（仅发送唤醒）
                    </option>
                    <option value="helper_only">
                      局域网助手（仅代唤醒）
                    </option>
                    <option value="helper_and_controller">
                      双向（发送 + 代唤醒）
                    </option>
                  </select>
                  <input
                    type="text"
                    value={importTargetMacs}
                    onChange={(e) => setImportTargetMacs(e.target.value)}
                    placeholder="附加目标 MAC（可选）"
                    className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 font-mono text-xs text-slate-900 dark:border-slate-700 dark:bg-slate-950 dark:text-white"
                  />
                  <input
                    type="text"
                    value={importSubnetCidr}
                    onChange={(e) => setImportSubnetCidr(e.target.value)}
                    placeholder="限定局域网网段如 192.168.1.0/24"
                    className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 font-mono text-xs text-slate-900 dark:border-slate-700 dark:bg-slate-950 dark:text-white"
                  />
                </div>
                <div className="mt-2.5 flex justify-end">
                  <button
                    disabled={importing}
                    onClick={() => void handleImportInvite()}
                    className="rounded-lg bg-blue-600 px-3.5 py-1.5 text-xs font-medium text-white transition hover:bg-blue-700 disabled:opacity-50"
                  >
                    {importing ? "导入中..." : "导入 WoL 通道"}
                  </button>
                </div>
              </div>

              {/* Configured Channels List */}
              <div className="space-y-2">
                <div className="text-xs font-semibold text-slate-700 dark:text-slate-200">
                  已配置 WoL 通道（本机 DPAPI 加密存储）
                </div>
                {(config?.channels ?? []).length === 0 ? (
                  <div className="rounded-xl border border-dashed border-slate-200 py-5 text-center text-xs text-slate-400 dark:border-slate-800">
                    尚未配置跨网 WoL 通道；同局域网直发 Magic Packet 无需通道即可使用。
                  </div>
                ) : (
                  (config?.channels ?? []).map((ch) => (
                    <div
                      key={ch.channel_id}
                      className="rounded-xl border border-slate-200 p-3 dark:border-slate-800"
                    >
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div>
                          <span className="text-xs font-semibold text-slate-900 dark:text-white">
                            {ch.label}
                          </span>
                          <span className="ml-2 font-mono text-[11px] text-slate-400">
                            #{ch.channel_id}
                          </span>
                        </div>
                        <div className="flex items-center gap-2">
                          <select
                            value={ch.role}
                            onChange={(e) =>
                              void handleRoleChange(
                                ch.channel_id,
                                e.target.value as WolChannelRole,
                              )
                            }
                            className="rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px] text-slate-800 dark:border-slate-700 dark:bg-slate-950 dark:text-slate-100"
                          >
                            <option value="controller_only">
                              {roleLabel("controller_only")}
                            </option>
                            <option value="helper_only">
                              {roleLabel("helper_only")}
                            </option>
                            <option value="helper_and_controller">
                              {roleLabel("helper_and_controller")}
                            </option>
                          </select>
                          <button
                            onClick={() =>
                              void handleDeleteChannel(ch.channel_id)
                            }
                            className="rounded-lg p-1.5 text-slate-400 hover:bg-rose-50 hover:text-rose-600 dark:hover:bg-rose-500/10 dark:hover:text-rose-400"
                            title="删除通道"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </button>
                        </div>
                      </div>
                      <div className="mt-2 flex flex-wrap items-center gap-2 text-[11px]">
                        <span className="text-slate-500">代唤醒目标 MAC：</span>
                        <input
                          type="text"
                          value={editingMacs[ch.channel_id] ?? ""}
                          onChange={(e) =>
                            setEditingMacs((prev) => ({
                              ...prev,
                              [ch.channel_id]: e.target.value,
                            }))
                          }
                          placeholder="AA:BB:CC:DD:EE:FF（多个逗号分隔）"
                          className="min-w-[210px] flex-1 rounded-md border border-slate-200 bg-white px-2 py-1 font-mono text-[11px] text-slate-800 dark:border-slate-700 dark:bg-slate-950 dark:text-slate-100"
                        />
                        {ch.lan_subnet_cidr && (
                          <span className="rounded-md bg-slate-100 px-2 py-0.5 font-mono text-slate-600 dark:bg-slate-800 dark:text-slate-300">
                            网段 {ch.lan_subnet_cidr}
                          </span>
                        )}
                      </div>
                    </div>
                  ))
                )}
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

export default WolWizardModal;
