const I18N = {
  zh: {
    title: "FineDesk — 零月费 HEVC 4:4:4 120Hz 开源超清远程桌面",
    nav_features: "核心功能",
    nav_guide: "上手教程",
    nav_compare: "为什么选 FineDesk",
    nav_security: "隐私与安全",
    nav_faq: "常见问题",
    nav_download: "免费下载",
    hero_badge: "开源免费 · GPL-3.0 · Windows 10/11 x64 · v0.2.0 正式发布",
    hero_h1_a: "零月费，原生像素级",
    hero_h1_b: "120Hz 超清远程桌面",
    hero_sub:
      "基于 Sunshine + Moonlight + Tailscale 深度打磨的开箱即用 Windows 远控客户端。HEVC 4:4:4 锐利字迹、8 位连接码零知识配对、锁屏前自启守护、远程开机与双栏不限速文件管理。",
    cta_primary: "下载全量离线安装包 (v0.2.0)",
    cta_offline: "全部版本 / 绿色便携包",
    cta_github: "GitHub 开源仓库",
    trust_free: "¥0 永久免费无会员",
    trust_444: "HEVC 4:4:4 1:1 像素对齐",
    trust_zero: "零遥测 · 零账号绑定",
    trust_gpl: "GPL-3.0 代码完全透明",
    cinema_title: "FineDesk v4.1 官方宣传片 · 1080p 60fps 实录",
    cinema_caption: "全流程实机特性展示：4:4:4 120Hz · 深浅主题 · 8 位码互信 · 悬浮顶边条 · P2P 对话 · 双栏文件管理 · 办公静音与实体麦守护",
    cinema_jump_guide: "刚安装好？直接看 2 分钟新手上手操作教程 ↓",
    guide_video_title: "FineDesk v1.1 新手上手操作教程 · 1080p 60fps 全步骤演示",
    guide_video_caption: "6 步从零配通：下载与安全放行 · 被控端生成 8 位码 · 主控端互信 · 顶边条切屏开麦 · 双栏传文件 / P2P 对话 / 临时协助 · 办公防打扰与实体麦守护",
    m1_title: "原生全色度采样",
    m1_desc: "代码、表格、设计稿细小文字与本地显示器一致锐利，告别 4:2:0 色度压缩发虚。",
    m2_title: "丝滑高刷 + 自动避坑",
    m2_desc: "自动钳制双端刷新率杜绝 Error 1610，自动识别老显卡避开 AV1 硬解黑屏。",
    m3_title: "永久免费零订阅",
    m3_desc: "不限画质、不限帧率、不限文件大小，流量直走你自己的局域网或 Tailscale 私网。",
    feat_eyebrow: "CAPABILITIES",
    feat_h2: "把顶级开源栈，做成商业级顺手体验",
    feat_sub: "无需手写配置文件、无需记端口与证书，安装后 30 秒即可建立长期免密超清远控。",
    f1_t: "8 位连接码 · 双向自动互信",
    f1_d: "被控端生成一次性 8 位短码（Argon2id + AES-256-GCM 端到端加密，阅后即焚），主控端输入自动入网并完成双向证书配对。",
    f2_t: "双栏双向文件管理器",
    f2_d: "像本地资源管理器一样浏览对端磁盘与文件夹，支持多文件与整目录直接拖拽，不限大小与数量，ZIP64 流式打包 + SHA256 校验。",
    f3_t: "原生虚拟麦克风 & 双向剪贴板",
    f3_d: "客户端 WASAPI 采集直通被控端 VB-CABLE 虚拟麦克风，连接自动开麦、断开自动关麦；支持 Ctrl+C ⇄ Ctrl+V 双向同步与 P2P 聊天。",
    f4_t: "极简悬浮顶边条 & 动态多屏",
    f4_d: "自动探测被控端 1–6 块真实显示器，顶部轻量控制条一键切屏、窗口/全屏切换、麦克风开关与一键断开。",
    f5_t: "办公防打扰守护",
    f5_d: "原生托盘常驻、开机静默自启（--minimized）、Tailscale 无人值守自愈，以及宿主机远控自动静音（断开自动恢复物理扬声器）。",
    f6_t: "无残留临时协助",
    f6_d: "一键发起 8 位临时协助邀请码，不泄露本机固定密码；对方断开连接后自动销毁邀请并撤销访客证书。",
    step_eyebrow: "QUICK START",
    step_h2: "三步，30 秒开启超清远程办公",
    step_sub: "不需要公网 IP、不需要租云服务器，两台 Windows 电脑装上即连。",
    s1_t: "被控电脑生成 8 位码",
    s1_d: "在办公室电脑打开 FineDesk，点击「生成专属连接码」，自动完成主机服务配置与加密短码投递。",
    s2_t: "主控电脑输入 8 位码",
    s2_d: "在家中笔记本点击蓝色「+ 添加电脑」，输入 8 位数字即可自动完成跨网连接与双向免密互信。",
    s3_t: "一键直达 120Hz 桌面",
    s3_d: "点击卡片「连接桌面」，自动协商 HEVC 4:4:4 1:1 画质、同步剪贴板与语音麦克风。",
    cmp_eyebrow: "COMPARISON",
    cmp_h2: "客观对比：FineDesk 解决了什么痛点？",
    cmp_sub: "兼顾开源串流的画质上限与商业远控的开箱体验。",
    sec_eyebrow: "PRIVACY & SECURITY",
    sec_h2: "默认零知识、默认零遥测、默认最小暴露",
    sec_sub: "你的画面、文件与密码只属于你自己的设备，不经过任何中心业务服务器。",
    sec1_t: "端到端零知识盲信箱（relay.finedesk.cc）",
    sec1_d: "8 位码在本地经 Argon2id 派生密钥并通过 AES-256-GCM 加密后才上传；中继仅存密文，默认 5 分钟过期且阅后即焚，支持一行命令自建替换。",
    sec2_t: "全链路直连 · 零视频中转",
    sec2_d: "远控画面、声音、麦克风、剪贴板与文件传输全部走局域网或你自己的 Tailscale WireGuard 加密隧道直连，无第三方查看画面。",
    sec3_t: "Windows DPAPI 本地硬件级加密",
    sec3_d: "本地保存的对端密码与凭据经 Windows DPAPI 绑定系统账户加密落盘；一键导出的诊断 ZIP 自动抹除证书、私钥与 tskey-*。",
    sec4_t: "严格来源网络隔离 & SHA256 锁定",
    sec4_d: "配对与文件端口仅放行 Tailscale CGNAT（100.64.0.0/10）及可选局域网，拒绝公网与 Fake-IP；所有上游组件安装前强制校验锁定 SHA256。",
    dl_eyebrow: "DOWNLOAD v0.2.0",
    dl_h2: "选择适合你的 Windows 安装包",
    dl_sub: "支持 Windows 10 / 11 64 位，永久免费，开源可审计。",
    dl1_badge: "强烈推荐 · 一步到位",
    dl1_t: "全量离线安装向导 (.exe)",
    dl1_d: "国内免代理一步到位安装程序：内置通过 SHA256 校验的官方 Sunshine、Moonlight 与 Tailscale，自动补装缺失组件并启用锁屏前守护服务（FineDeskService），后续支持应用内推送与 SHA-256 一键自动更新。",
    dl1_btn: "下载全量安装包 (.exe)",
    dl2_badge: "绿色离线 · 免安装",
    dl2_t: "离线全量整合包 (.zip)",
    dl2_d: "免安装绿色离线包：内置通过 SHA256 校验的官方 Sunshine、Moonlight Portable、Tailscale 安装包与 .portable 标记，解压到固定目录（如 D:\\FineDesk）即可离线部署。",
    dl2_btn: "下载绿色离线包",
    dl3_badge: "极客绿软",
    dl3_t: "轻量便携版 (.zip)",
    dl3_d: "仅 5.05 MiB 单体绿色压缩包（内置 .portable 标记防误覆写），适合已有组件环境或覆盖升级；配置保存在 %APPDATA%\\FineDesk\\，升级不丢设备。",
    dl3_btn: "下载轻量便携版",
    smart_title: "关于 Windows SmartScreen 蓝色拦截提示：",
    smart_body:
      "FineDesk v0.2.0 为个人/社区免费开源发布，尚未购买商业 EV 代码签名证书。首次双击时若 Windows 弹出「已保护你的电脑」，点击「更多信息」→「仍要运行」即可。你可以核对下方 SHA256SUMS.txt 或直接从 GitHub 源码自行编译。",
    faq_eyebrow: "FAQ",
    faq_h2: "常见问题",
  },
  en: {
    title: "FineDesk — Zero-Cost HEVC 4:4:4 120Hz Open-Source Remote Desktop",
    nav_features: "Features",
    nav_guide: "Guide",
    nav_compare: "Compare",
    nav_security: "Privacy & Security",
    nav_faq: "FAQ",
    nav_download: "Download",
    hero_badge: "Open Source · GPL-3.0 · Windows 10/11 x64 · v0.2.0 Release",
    hero_h1_a: "Zero-Cost, Pixel-Sharp",
    hero_h1_b: "120Hz Remote Desktop",
    hero_sub:
      "An open-source Windows orchestrator turning Sunshine + Moonlight + Tailscale into a turnkey remote desktop client: HEVC 4:4:4 text clarity, 8-digit zero-knowledge pairing, pre-login lock-screen service guard, Wake-on-LAN, and unlimited dual-pane file transfer.",
    cta_primary: "Download All-in-One Setup (v0.2.0)",
    cta_offline: "All Packages / Portable",
    cta_github: "View on GitHub",
    trust_free: "$0 Forever · No Paywalls",
    trust_444: "HEVC 4:4:4 1:1 Pixel Alignment",
    trust_zero: "Zero Telemetry · No Accounts",
    trust_gpl: "GPL-3.0 Transparent Source",
    cinema_title: "FineDesk v4.1 Official Showcase · 1080p 60fps",
    cinema_caption: "Real workflows: 4:4:4 120Hz · Light/Dark themes · 8-digit trust · Slim overlay bar · P2P chat · Dual-pane files · Host auto-mute & mic guard",
    cinema_jump_guide: "New to FineDesk? Watch the 2-minute step-by-step setup guide ↓",
    guide_video_title: "FineDesk v1.1 Step-by-Step Onboarding Guide · 1080p 60fps",
    guide_video_caption: "6-step walkthrough: Install & SmartScreen · 8-digit host code · Mutual trust · Overlay bar & mic · Files / P2P chat / temp invite · Office guard",
    m1_title: "Native Chroma Fidelity",
    m1_desc: "Crisp IDE fonts, spreadsheets, and UI pixels indistinguishable from a local monitor—no 4:2:0 color blur.",
    m2_title: "Silky High Refresh + Guards",
    m2_desc: "Automatic refresh-rate clamping prevents Error 1610, and GPU detection blocks incompatible AV1 decode.",
    m3_title: "Zero Monthly Subscriptions",
    m3_desc: "No bitrate caps, no FPS locks, no file-size limits. Traffic flows directly over LAN or your own Tailscale mesh.",
    feat_eyebrow: "CAPABILITIES",
    feat_h2: "Open-source streaming ceiling, commercial-grade polish",
    feat_sub: "No config files, port juggling, or manual certificate pairing—connect in 30 seconds.",
    f1_t: "8-Digit Code · Mutual Trust",
    f1_d: "Generate a one-time 8-digit code encrypted locally with Argon2id + AES-256-GCM (burn-after-read) for instant bidirectional pairing.",
    f2_t: "Dual-Pane File Manager",
    f2_d: "Browse remote drives and folders side-by-side with zero file-size or item-count caps, ZIP64 folder streaming, and SHA256 verification.",
    f3_t: "Native Mic Passthrough & Clipboard",
    f3_d: "Client WASAPI capture to host VB-CABLE virtual mic (auto-on on connect, auto-off on disconnect), plus Ctrl+C ⇄ Ctrl+V sync & P2P chat.",
    f4_t: "Slim Overlay Bar & Dynamic Multi-Display",
    f4_d: "Detects 1–6 real host monitors automatically with 1-click display switch, fullscreen/window toggle, mic switch, and instant disconnect.",
    f5_t: "Office-Ready Unattended Guard",
    f5_d: "Native tray residency, silent boot autostart (--minimized), Tailscale unattended service recovery, and host auto-mute during remote sessions.",
    f6_t: "Zero-Residue Temp Assistance",
    f6_d: "Share an 8-digit temporary invite without revealing your permanent password; guest certificates auto-revoke upon disconnect.",
    step_eyebrow: "QUICK START",
    step_h2: "Up and running in 30 seconds",
    step_sub: "No public IP or paid relay server required—just two Windows PCs.",
    s1_t: "Generate 8-Digit Code on Host",
    s1_d: "Open FineDesk on your office PC and click Generate Share Code to auto-configure the host and publish an encrypted one-time code.",
    s2_t: "Enter Code on Your Laptop",
    s2_d: "Click + Add Computer on your client PC and type the 8 digits to auto-join and establish passwordless bidirectional trust.",
    s3_t: "Connect at 120Hz 4:4:4",
    s3_d: "Hit Connect Desktop for instant 1:1 borderless fullscreen streaming with synced clipboard and virtual microphone.",
    cmp_eyebrow: "COMPARISON",
    cmp_h2: "Why FineDesk?",
    cmp_sub: "Combining the raw performance of native open-source streaming with zero-friction daily usability.",
    sec_eyebrow: "PRIVACY & SECURITY",
    sec_h2: "Zero-Knowledge, Zero-Telemetry, Least Privilege",
    sec_sub: "Your screen, files, and credentials stay strictly between your own machines.",
    sec1_t: "Zero-Knowledge Blind Mailbox (relay.finedesk.cc)",
    sec1_d: "8-digit codes derive keys locally via Argon2id + AES-256-GCM. The relay sees only opaque ciphertext, expires in 5 min, burns after read, and is self-hostable.",
    sec2_t: "Direct P2P Data Path",
    sec2_d: "All video, audio, microphone, clipboard, and file traffic travels directly over your LAN or your own Tailscale WireGuard mesh.",
    sec3_t: "Windows DPAPI Local Encryption",
    sec3_d: "Saved peer passwords and host secrets are encrypted at rest via Windows DPAPI; exported diagnostic ZIPs auto-redact all certificates and keys.",
    sec4_t: "Strict Network Scope & SHA256 Lock",
    sec4_d: "Bridge endpoints only accept Tailscale CGNAT (100.64.0.0/10) and optional private LAN; every upstream binary is verified against pinned SHA256 hashes.",
    dl_eyebrow: "DOWNLOAD v0.2.0",
    dl_h2: "Choose your Windows package",
    dl_sub: "Windows 10 / 11 x64 · Free forever · GPL-3.0 open source.",
    dl1_badge: "Recommended · All-in-One",
    dl1_t: "All-in-One Offline Setup (.exe)",
    dl1_d: "System-wide NSIS wizard embedding SHA256-verified Sunshine, Moonlight Portable, and Tailscale. Auto-installs missing engines and the Session 0 lock-screen guard (FineDeskService), with in-app SHA-256 one-click auto-updates.",
    dl1_btn: "Download Setup (.exe)",
    dl2_badge: "Portable Offline",
    dl2_t: "All-in-One Offline Bundle (.zip)",
    dl2_d: "Pre-bundles SHA256-verified official Sunshine, Moonlight Portable, Tailscale installers, and .portable marker for instant offline deployment.",
    dl2_btn: "Download Offline Bundle",
    dl3_badge: "Lightweight",
    dl3_t: "Portable Archive (.zip)",
    dl3_d: "Compact 5.05 MiB portable archive with .portable marker. Configs persist under %APPDATA%\\FineDesk\\ so upgrades never wipe saved devices.",
    dl3_btn: "Download Portable (.zip)",
    smart_title: "About Windows SmartScreen warning:",
    smart_body:
      "FineDesk v0.2.0 is an independent free open-source release without a commercial EV code-signing certificate yet. If SmartScreen appears, click 'More info' → 'Run anyway', verify SHA256SUMS.txt, or build directly from source on GitHub.",
    faq_eyebrow: "FAQ",
    faq_h2: "Frequently Asked Questions",
  },
};

function applyLang(lang) {
  const dict = I18N[lang] || I18N.zh;
  document.documentElement.lang = lang === "en" ? "en" : "zh-CN";
  document.title = dict.title;
  document.querySelectorAll("[data-i18n]").forEach((el) => {
    const key = el.getAttribute("data-i18n");
    if (dict[key]) {
      el.textContent = dict[key];
    }
  });
  const btn = document.getElementById("lang-toggle");
  if (btn) {
    btn.textContent = lang === "en" ? "中文" : "EN";
  }
  try {
    localStorage.setItem("finedesk_web_lang", lang);
  } catch {}
}

document.addEventListener("DOMContentLoaded", () => {
  let saved = "zh";
  try {
    const s = localStorage.getItem("finedesk_web_lang");
    if (s === "en" || s === "zh") saved = s;
  } catch {}
  applyLang(saved);

  const btn = document.getElementById("lang-toggle");
  if (btn) {
    btn.addEventListener("click", () => {
      const next = document.documentElement.lang === "en" ? "zh" : "en";
      applyLang(next);
    });
  }
});
