# FineDesk · 项目立项与工程经验种子文档（2026-12-02）

> 本文档完整沉淀了 2026-12-02 实战验证并调通的“**超越 ToDesk 清晰度、零月费、P2P 直连、1:1 像素对齐**”远程桌面方案的全部一手架构决策、已验证参数、避坑铁律与产品路线图，供后续独立项目开发直接继承，避免重踩任何已解决的坑。

---

## 一、项目定位与核心愿景

- **项目名称**：**FineDesk**（精细桌面，GitHub 检索无热门远控撞车）
- **核心定位**：基于开源顶级串流栈（`Sunshine + Moonlight`）与零月费内网穿透（`Tailscale BYON`）打造的一款**面向办公与高画质远控的开箱即用一体化客户端**。
- **差异化护城河**：不做重造 C++ 编解码器、也不做需要烧钱托管中继服务器的闭源套壳，而是用精致的桌面编排外壳，彻底解决普通人折腾开源串流的 **8 大死穴**（Fake-IP 劫持、显卡编码不匹配、刷新率超限切屏失败、窗口化二次压糊、全屏找不到关闭按钮、双屏切换门槛高、网页配对机翻复杂等），做到“像 ToDesk 一样双击即用，画质和流畅度吊打商业远控”。

---

## 二、已验证的核心架构与上游组件

| 层级 | 组件 | 已验证版本 | 开源协议 | 关键角色与选型依据 |
|---|---|---|---|---|
| **被控端编码引擎** | [SunshineStream/Sunshine](https://github.com/SunshineStream/Sunshine) | `v2026.914.233613` | GPL-3.0 | 宿主机 GPU 硬件编码（NVENC HEVC 4:4:4）、原生支持 `dd_*` 自动切分辨率与断开还原、无需第三方虚拟显卡驱动（也可避免与其他虚拟屏冲突） |
| **主控端解码引擎** | [moonlight-stream/moonlight-qt](https://github.com/moonlight-stream/moonlight-qt) | `v6.2.0` (Portable) | GPL-3.0 | D3D11 低延迟硬件解码渲染、支持 `portable.dat` 便携 INI 配置、支持 YUV 4:4:4 与 120Hz+ |
| **底层穿透组网层** | [tailscale/tailscale](https://github.com/tailscale/tailscale) | `1.104.7` (Windows MSI) | BSD-3-Clause | **BYON（用户自带账号）**：免费个人版支持 100 台设备、支持 AuthKey 免浏览器入网、国内满锥 NAT 下 P2P 直连成功率极高、无官方停服风险。<br>*（避坑记录：`EasyTier` 原官方公共节点 `public.easytier.cn:11010` 在 2026 年已下线 NXDOMAIN，且社区公益节点稳定性不可控，因此不能作为默认开箱依赖，仅可作为高级用户“自有节点”备选。）* |
| **应急兜底通道** | Windows Pro 原生 RDP | 系统内置 | — | 纯指令级文字清晰度 + 本地磁盘映射传文件；防火墙必须强制限定仅 `100.64.0.0/10` 网段入站，绝不暴露公网或办公局域网 |

---

## 三、2026-12-02 实战踩坑与硬核工程铁律（必须固化进软件自动化逻辑）

### 1. 消灭非整数缩放糊字（1:1 像素对齐铁律）
- **现象**：宿主机保持 `2560×1440` 而客户端以 `1080p` 请求串流时，画面经历 `1.33x` 非整数降采样，汉字笔画严重发虚；若客户端同时处于“窗口化”模式，标题栏+任务栏还会导致二次压缩成 ~`1008p` 彻底糊掉。
- **硬性方案**：
  - 主控端必须默认采用 **无边框全屏（`windowmode=1`）** 或 **真全屏（`windowmode=0`）**，禁止在非 1:1 窗口化下强行缩放；
  - 宿主机 Sunshine `sunshine.conf` 必须配置：
    ```ini
    dd_configuration_option = verify_only
    dd_resolution_option = auto
    dd_refresh_rate_option = auto
    dd_config_revert_on_disconnect = enabled
    dd_config_revert_delay = 1500
    ```
  - 主控端 Moonlight 必须开启 **`gameopts=true`（优化游戏设置）**，否则 Sunshine 不会触发 `dd_resolution_option = auto` 自动切屏；
  - **注意**：退出串流后分辨率会在 `1.5s` 自动恢复，但 Windows 原生特性会导致切回 2K 时右侧边缘桌面图标被短暂收拢，属系统正常行为；**切勿**再去写强改桌面图标为 `32px` 的驻留脚本（极影响原机观感）。

### 2. 刷新率上限防爆机制（拦截 `Error 1610 / DisplayModePrepFailed`）
- **实锤故障**：笔记本为 `144Hz`、台式机显示器最高 `120Hz` 时，若 Moonlight 请求 `144fps`，Sunshine 会向 Windows 请求 `1920x1080 @ 144Hz`，直接触发 `Error 1610 / DisplayModePrepFailed`，导致整个分辨率切换失败并退回 `2560×1440` 糊字状态！
- **软件自动化要求**：FineDesk 必须调用 Windows Display API（`EnumDisplaySettings` / `QueryDisplayConfig`）读取宿主机当前主屏支持的最大刷新率与分辨率模式，在生成配置或连接前**自动将客户端请求帧率钳制在宿主机实际支持上限（如 `120Hz`）**，或提供“仅同步分辨率、不同步刷新率（`dd_refresh_rate_option = disabled`）”开关。

### 3. 双端 GPU 编解码能力矩阵自检（防 AV1 误开变软解）
- **实测案例**：被控端 `RTX 5060 Ti` 支持 `H.264 / HEVC / AV1`，主控端 `RTX 2070`（Turing）支持 **`HEVC 4:4:4` 硬解**，但**不支持 AV1 硬解**。
- **硬性方案**：
  - 主控端锁死 `HEVC + YUV 4:4:4 + 强制硬件解码`（`videocfg=2`, `yuv444=true`, `videodec=1`），绝对禁止对 Turing 及更早显卡下发 AV1；
  - 宿主机 `sunshine.conf` 高画质配置：
    ```ini
    encoder = nvenc
    upnp = disabled
    address_family = ipv4
    hevc_mode = 0
    nvenc_preset = 4
    nvenc_twopass = full_res
    nvenc_spatial_aq = enabled
    ```
  - 实测在 `1920×1080 @ 120Hz`、`50–80 Mbps` 下，`sunshine.log` 成功创建 `NvEnc: created encoder v1300 HEVC P4 async yuv444 two-pass rfi spatial-aq`，清晰度达到像素级 1:1 锐利。

### 4. Sunshine Windows 服务路径与初始化时序坑
- `SunshineService` 的服务 `PathName` 指向 `C:\Program Files\Sunshine\tools\sunshinesvc.exe`，但其**真实工作配置目录在上一级**：`C:\Program Files\Sunshine\config\sunshine.conf`（切勿取 `Split-Path $PathName` 误写入 `tools\config\`）。
- 重启 `SunshineService` 后，编码器自检探测需要约 **15–25 秒**，之后才会绑定监听 `47984 / 47989 / 47990 / 48010`；软件安装向导必须轮询健康接口而非只看服务 `Running`。

### 5. 国内代理 / TUN 模式自动避让（Clash / Mihomo / MESL）
- 若宿主机（或主控端）开着 Clash/Mihomo TUN 模式：
  - 必须写入 `DIRECT` 规则：`PROCESS-NAME,tailscaled.exe,DIRECT`、`PROCESS-NAME,tailscale.exe,DIRECT`、`PROCESS-NAME,sunshine.exe,DIRECT`；
  - 必须将 `+.tailscale.com` 与 `+.tailscale.io` 加入 `dns.fake-ip-filter`，防止 `198.18.x.x` Fake-IP 掩盖真实解析（尤其是测试连通性时易产生 `0.8ms` 本地假象）；
  - 确认 `tun.route-exclude-address` 包含 `100.64.0.0/10`（CGNAT / Tailscale 网段）。

### 6. Moonlight Portable 配置契约（`v6.2.0` 已源码核验）
- 当 `Moonlight.exe` 同目录存在 `portable.dat` 文件时，Qt `QSettings` 自动切为便携 INI 模式，读取路径为：
  `.\Moonlight Game Streaming Project\Moonlight.ini`（`[General]` 段）。
- 已验证核心键名：
  `width`, `height`, `fps`, `bitrate`, `unlockbitrate`, `autoadjustbitrate`, `videocfg` (`2`=HEVC), `yuv444` (`true`), `videodec` (`1`=ForceHardware), `windowmode` (`1`=BorderlessFullscreen), `hdr` (`false`), `vsync` (`true`), `framepacing` (`true`), `gameopts` (`true`), `mouseacceleration` (`true`, 即桌面绝对鼠标模式), `capturesyskeys` (`1`=Fullscreen), `language` (`3`=简体中文), `defaultver` (`2`).
- **注意**：启动 `Moonlight.exe` 时务必将其所在目录设为当前工作目录（`WorkingDirectory`），否则找不到 `portable.dat`。

### 7. Windows 自动化脚本避坑
- 用 `.bat` 做安装/提权外壳极易踩坑（例如文件名含括号 `()` 导致 `cmd /c` 自提权解析崩溃、`msiexec` 未等待导致后续步骤找不到 exe）；FineDesk 作为正式软件应全部采用**原生编译可执行程序**（如 Rust/Tauri 或 C#/.NET）调用 Win32 API、等待子进程退出码并处理 UAC。
- Windows `TermService` 受 SCM 保护，运行状态下直接 `Restart-Service TermService -Force` 会报错（ExitCode 1）；启用 `fDenyTSConnections=0` 后若需要即时启用 RDP，应检测 `3389` 是否在监听，未监听则友好提示用户重启一次电脑即可生效。

### 8. 多屏切换与办公交互短板补齐
- Sunshine 原生支持 **`Ctrl + Alt + Shift + F1/F2`** 切换主/副屏，**`Ctrl + Alt + Shift + Q`** 退出串流，**`Ctrl + Alt + Shift + S`** 看实时统计浮层；
- 但普通用户根本记不住四键组合，且全屏模式下没有关闭按钮；这是 FineDesk 主控端 UI 最应该发力的体验点（顶部触控/鼠标悬停隐形控制条 + 自动提醒切副屏时保持原生分辨率时的缩放差异）。

---

## 四、MVP 分阶段路线图

> **建议技术栈**：**Tauri 2 (Rust + Web/React/Vue)** 或 **.NET 8 (WPF / WinUI 3)**——待新对话结合构建体积、Windows 系统 API 调用便捷度与后续跨平台需求敲定。

### Phase 1：MVP 实用版（先做出自己每天离不开的形态）
1. **被控端（Office Host 模式）一键体检与部署**：
   - 自动检测 GPU 编解码能力（NVENC / QSV / AMF）、物理屏列表与刷新率上限、是否安装旧虚拟屏冲突驱动、是否存在 Clash/Mihomo TUN 代理；
   - 一键完成 Tailscale + Sunshine 安装与最佳参数写入（自动钳制刷新率上限），可选一键放行仅限 `100.64.0.0/10` 的原生 RDP；
   - 一键生成包含预设 `Moonlight.ini` + 节点 IP +（可选一次性/可复用）AuthKey 的 **主控端便携配置包**。
2. **主控端（Laptop Client 模式）极简启动器 + 隐形悬浮控制条**：
   - 像 ToDesk 一样输入/导入设备卡片一键连接（自动确保 Tailscale 入网并探测 P2P 直连延迟）；
   - 在 Moonlight 串流窗口之上挂载一层**仅在鼠标移到屏幕顶部正中 `1px` 热点才滑出的极简悬浮条**（平时 0 遮挡）：
     - 一键退出串流（模拟发送安全退出或终止会话）；
     - 一键切主屏 / 副屏（发送 `Ctrl+Alt+Shift+F1/F2`）；
     - 实时显示当前连接方式（P2P 直连 / DERP 中继）、延迟（ms）与码率切换。

### Phase 2：GitHub 公开发布成熟版
1. **接管 Sunshine Local HTTPS API（`:47990`）**：在 FineDesk 界面内直接完成首次密码初始化与 4 位 PIN 码配对，彻底告别打开浏览器点「高级 → 继续前往 → 别针」的割裂体验；
2. **Tailscale 设备状态与防过期向导**：可视化展示在线设备、提示给关键设备开启「Disable key expiry」及入网后撤销 AuthKey；
3. **跨平台扩展与开源基建**：支持 macOS / Linux 主控端；配置 GitHub Actions 自动编译与 SHA256 发布；完善中英文 README、贡献指南与上游依赖声明。

---

## 五、开源合规与安全红线（不可突破）

1. **开源协议强制 GPL-3.0**：`Sunshine` 与 `moonlight-qt` 均采用强传染性的 **GPL-3.0**。FineDesk 若打包或深度集成两者，必须以 **GPL-3.0** 开源全部源码、完整保留上游版权与 LICENSE 声明，严禁闭源或商用闭源套壳。
2. **坚持 BYON（Zero Server Cost）**：绝不把作者个人服务器写死为公共免费中继，避免带宽账单爆炸或重蹈公共节点停服覆辙。
3. **凭证安全**：任何导出的主控端打包配置中若包含 Tailscale AuthKey，必须在 UI 上以醒目警告提示“勿分享给他人”并引导“主控端入网后立即撤销该 AuthKey”。
4. **最小防火墙暴露**：应急 RDP（`3389`）规则必须严格锁定 `RemoteAddress = 100.64.0.0/10`，严禁向公网或局域网全开放。
