# FineDesk

> **Zero-cost, pixel-sharp (HEVC 4:4:4 @ 120Hz) open-source remote desktop orchestrator.**  
> 把 `Sunshine + Moonlight + Tailscale` 打磨成如商业软件般开箱即用的超清远程桌面客户端（GPL-3.0）。

## 为什么做 FineDesk？

商业远控免费版常伴随画质压缩、帧率限制、弹窗广告与残余虚拟驱动；而开源天花板组合 `Sunshine + Moonlight + Tailscale` 虽然能跑出 **120Hz + YUV 4:4:4 原生级清晰度** 与 **国内 P2P 满速直连**，却极易在配置过程中踩中代理 Fake-IP 劫持、Refresh Rate `Error 1610`、AV1 硬解不兼容、窗口化二次缩放发糊、全屏缺少退出按钮等工程暗坑。

**FineDesk** 的目标是将这套极客栈的所有最佳实践自动化、图形化、傻瓜化。

## 项目状态

- 当前阶段：**立项与 MVP 规划阶段**
- 完整架构决策、已验证参数与 8 条实战避坑指南请先阅读：[`PROJECT_SEED.md`](./PROJECT_SEED.md)

## 上游致谢与协议

FineDesk 计划基于以下优秀开源项目构建（本项目将严格遵循 **GPL-3.0** 协议开源）：
- [SunshineStream/Sunshine](https://github.com/SunshineStream/Sunshine) (GPL-3.0)
- [moonlight-stream/moonlight-qt](https://github.com/moonlight-stream/moonlight-qt) (GPL-3.0)
- [tailscale/tailscale](https://github.com/tailscale/tailscale) (BSD-3-Clause)
