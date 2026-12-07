<div align="center">

# FineDesk

**零月费 · 原生像素级清晰（HEVC 4:4:4 @ 120Hz）开源 Windows 远程桌面客户端**

[简体中文](./README.md) · [English](./README.en.md) · [官网 finedesk.cc](https://finedesk.cc) · [隐私声明](./PRIVACY.md) · [安全架构](./SECURITY.md) · [更新日志](./CHANGELOG.md)

[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-blue.svg)](./LICENSE)
[![Platform: Windows x64](https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D4.svg)](https://github.com/FineDesk/FineDesk/releases)
[![Version: v0.1.0](https://img.shields.io/badge/Release-v0.1.0-emerald.svg)](https://github.com/FineDesk/FineDesk/releases)

</div>

---

## 官方宣传片（v4.1 · 实机特性展示）

https://github.com/user-attachments/assets/dc3a2fa9-9f31-41ed-bc58-c09da9e3c4df

> 也可前往官网在线观看 1080p 60fps 流畅版：[finedesk.cc](https://finedesk.cc)，或在 Releases 下载 1080p 60fps 母带版：[FineDesk-Promo-v4.1-zh.mp4](https://github.com/FineDesk/FineDesk/releases/download/v0.1.0/FineDesk-Promo-v4.1-zh.mp4)。

---

## 为什么做 FineDesk？

商业远程桌面免费版常受限于画质压缩发糊、帧率限制、强制弹窗与按年订阅收费；而开源串流天花板组合 `Sunshine + Moonlight + Tailscale` 虽然能跑到 **HEVC 4:4:4 原生像素对齐 + 120Hz 高刷 + WireGuard P2P 直连**，却让普通用户频繁踩坑：

- 代理 Fake-IP 劫持导致 P2P 打洞失败
- 高刷屏触发 Sunshine/Moonlight `Error 1610`
- 老显卡强制 AV1 硬解黑屏
- 窗口化二次缩放导致文字发虚
- 全屏缺少退出/切屏悬浮控制条
- 每次换电脑都要翻网页、输密码、手动配对证书与配置系统自启

**FineDesk** 基于 **Tauri v2 + Rust + React**，将这套顶级开源栈完整编排为**零学习成本、开箱即用、零月费、零遥测**的 Windows 超清远程桌面工具。

---

## 核心特性（v0.1.0 全部实测可用）

| 能力模块 | 核心亮点 |
| :--- | :--- |
| **原生级超清画质** | 默认协商 **HEVC 4:4:4 + 1:1 无缩放全屏 + 最高 120Hz**；内置 `流畅 15M` / `超清 35M` / `极致 90M` 三档画质，自动钳制客户端与主机刷新率上限，自动避开不支持 AV1 的老 GPU（如 RTX 20 系） |
| **8 位连接码 · 双向自动互信** | 被控端生成一次性 **8 位短码**（零知识端到端加密存入盲信箱 `relay.finedesk.cc`，阅后即焚），主控端输入即自动完成跨网入网、证书配对与双向互信，两台电脑之后互控零密码直连 |
| **无残留临时协助** | 生成 8 位临时协助邀请码，不暴露本机固定密码；默认**断开连接后自动销毁邀请并撤销访客证书** |
| **悬浮顶边条 & 动态多屏** | 极简浅色顶部控制条，自动探测被控端 **1–6 块真实显示器数量**，支持一键切屏、窗口/全屏切换、麦克风开关、文件与聊天入口、一键断开 |
| **双栏双向文件管理器** | 类似经典 FTP / 商业远控的左右双栏文件传输：支持直接浏览对端磁盘与任意目录、单文件/多文件/整文件夹拖拽传输，**不限文件大小与数量**（ZIP64 流式打包 + 端到端 SHA256 校验） |
| **原生语音麦克风直通** | 客户端 WASAPI 采集 + 被控端 VB-CABLE 虚拟麦克风回放，连接远控自动开麦、断开自动关麦，支持在远端直接开语音会议或语音输入 |
| **双向剪贴板 & P2P 聊天** | `Ctrl+C ⇄ Ctrl+V` 双向剪贴板同步 + 局域网/私网直连文字聊天与文件互发 |
| **办公防打扰守护** | 最小化到原生系统托盘、**开机静默自启（`--minimized`）**、Tailscale 无人值守服务开机自愈与崩溃自动拉起、**宿主机远控自动静音**（通过 Sunshine `virtual_sink` 切离物理扬声器，断开自动恢复） |
| **升级不丢配置** | 设备列表、加密凭据（Windows DPAPI 保护）与偏好设置统一持久化在 `%APPDATA%\FineDesk\`，覆盖升级或更换目录不丢数据 |

---

## 下载与安装（Windows 10 / 11 x64）

前往 [GitHub Releases](https://github.com/FineDesk/FineDesk/releases) 或官网 [finedesk.cc](https://finedesk.cc) 下载适合你的版本：

1. **标准安装版（推荐）**：`FineDesk_0.1.0_x64-setup.exe`
   - 标准向导安装，自动创建桌面快捷方式与开始菜单入口，支持控制面板干净卸载；首次配置主机/客户端组件时自动校验 SHA256 下载官方组件。
2. **国内离线全量整合包（推荐无代理环境）**：`FineDesk-v0.1.0-Windows-x64-Offline.zip`
   - 已内置经过 SHA256 锁定校验的官方 `Sunshine`、`Moonlight Portable` 与 `Tailscale` 安装包，解压到固定目录（如 `D:\FineDesk`）即可离线 1 秒完成部署，避免直连 GitHub 慢或超时。
3. **轻量便携版**：`FineDesk-v0.1.0-Windows-x64-Portable.zip`
   - 单体绿色版，解压到固定目录即可运行（**请勿在压缩软件预览窗口内直接双击运行**，否则无法写入开机自启）。

> **关于 Windows Defender SmartScreen 提示**
> FineDesk 是完全免费的个人/社区开源项目，目前 v0.1.0 二进制尚未购买商业 EV 代码签名证书。首次双击安装包或程序时，Windows 可能弹出蓝色“Windows 已保护你的电脑”提示：
> 点击 **「更多信息」 → 「仍要运行」** 即可。你随时可以核对 Release 页面附带的 `SHA256SUMS.txt` 或直接从本仓库自行编译验证。

---

## 30 秒快速上手（含 2 分钟视频教程 · v1.1）

https://github.com/user-attachments/assets/2390aaf8-9b37-4e4b-a063-3d782df72f0b

> 也可前往官网在线观看 1080p 60fps 流畅版：[finedesk.cc/#guide](https://finedesk.cc/#guide)，或在 Releases 下载 1080p 60fps 母带版：[FineDesk-Guide-v1.1-zh.mp4](https://github.com/FineDesk/FineDesk/releases/download/v0.1.0/FineDesk-Guide-v1.1-zh.mp4)。

1. **在被控电脑（如办公室台式机）**：
   - 打开 FineDesk，点击底部「启用本机被控 / 生成专属连接码」→ 自动完成主机端配置并生成 **8 位连接码**（5 分钟有效、阅后即焚）。
   - 如需跨外网直连，按引导登录一次你自己的 Tailscale 免费账号（BYON 私有加密网，流量不经任何第三方中转服务器）。
2. **在主控电脑（如家里笔记本）**：
   - 打开 FineDesk，点击蓝色 **「+ 添加电脑」** → 输入 8 位连接码 → 自动完成入网与双向免密配对。
   - 点击设备卡片上的 **「连接桌面」**，即刻进入 120Hz 原生超清桌面。

---

## 隐私与安全模型

- **零遥测 / 零账号体系**：FineDesk 不收集设备指纹、使用统计、远控画面、剪贴板或任何用户数据。
- **零知识 8 位码盲信箱**：8 位连接码在本地经 **Argon2id + AES-256-GCM** 派生加密密钥，云端盲信箱（默认 `https://relay.finedesk.cc`）只存储不可解开的密文信封，最多存活 5 分钟且**阅后即焚**；你也可以一键自建私有盲信箱替换默认地址（见 [`server/finedesk-relay/`](./server/finedesk-relay/README.md)）。
- **本地凭据硬件级加密**：已保存的对端访问密码与主机凭据通过 Windows 原生 **DPAPI** 绑定当前系统账户加密落盘，绝不写明文。
- **最小端口暴露**：FineDesk 仅在 `100.64.0.0/10`（Tailscale 私网）及可选私有局域网内开放配对/文件桥接端口，严禁对公网裸露。

详见 [`PRIVACY.md`](./PRIVACY.md) 与 [`SECURITY.md`](./SECURITY.md)。

---

## 从源码构建

环境要求：Windows 10/11 x64、Node.js 20+、Rust Stable（MSVC 工具链）、WebView2 Runtime（Win11 内置）。

```powershell
# 1. 安装前端依赖
npm ci

# 2. 运行全仓单元测试
cargo test --workspace

# 3. 编译生产版本（嵌入前端资源与默认盲信箱地址）
$env:FINEDESK_DEFAULT_RELAY_URL = "https://relay.finedesk.cc"
npm run build
cargo build --release --manifest-path src-tauri/Cargo.toml --features custom-protocol

# 4. 构建标准 NSIS 安装包
npx tauri build --bundles nsis
```

---

## 上游开源致谢与许可

FineDesk 严格遵循 **GNU General Public License v3.0 (`GPL-3.0-only`)** 开源，完整条款见 [`LICENSE`](./LICENSE) 与 [`THIRD_PARTY_NOTICES.md`](./THIRD_PARTY_NOTICES.md)。

衷心感谢以下优秀上游项目：
- [SunshineStream/Sunshine](https://github.com/SunshineStream/Sunshine)（`GPL-3.0`）— 宿主机硬件加速采集与串流引擎
- [moonlight-stream/moonlight-qt](https://github.com/moonlight-stream/moonlight-qt)（`GPL-3.0`）— 客户端硬件加速解码与渲染引擎
- [tailscale/tailscale](https://github.com/tailscale/tailscale)（`BSD-3-Clause`）— BYON WireGuard 加密私网与 P2P 穿透
- [Tauri](https://github.com/tauri-apps/tauri)、[windows-rs](https://github.com/microsoft/windows-rs)、React、Vite、Tailwind CSS、Lucide Icons
