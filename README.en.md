<div align="center">

# FineDesk

**Zero-cost, pixel-sharp (HEVC 4:4:4 @ 120Hz) open-source Windows remote desktop client**

[简体中文](./README.md) · [English](./README.en.md) · [Website (finedesk.cc)](https://finedesk.cc) · [Privacy](./PRIVACY.md) · [Security](./SECURITY.md) · [Changelog](./CHANGELOG.md)

[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-blue.svg)](./LICENSE)
[![Platform: Windows x64](https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D4.svg)](https://github.com/FineDesk/FineDesk/releases)
[![Version: v0.1.0](https://img.shields.io/badge/Release-v0.1.0-emerald.svg)](https://github.com/FineDesk/FineDesk/releases)

</div>

---

## Official Showcase Video (v4.1)

https://github.com/user-attachments/assets/dc3a2fa9-9f31-41ed-bc58-c09da9e3c4df

> Watch the 1080p 60fps stream at [finedesk.cc](https://finedesk.cc) or download the 60fps master file from Releases: [FineDesk-Promo-v4.1-zh.mp4](https://github.com/FineDesk/FineDesk/releases/download/v0.1.0/FineDesk-Promo-v4.1-zh.mp4) *(Chinese narration with UI showcase)*.

---

## Overview

**FineDesk** orchestrates the proven open-source streaming stack (`Sunshine + Moonlight + Tailscale`) into a commercial-grade, zero-subscription Windows remote desktop experience built with **Tauri v2, Rust, and React**.

### Key Highlights (`v0.1.0`)
- **Pixel-Sharp HEVC 4:4:4 @ 120Hz**: 1:1 borderless fullscreen alignment, automatic host/client refresh-rate clamping (prevents `Error 1610`), automatic AV1 guard for older GPUs (e.g. RTX 20-series), and 3 quality presets (`15 / 35 / 90 Mbps`).
- **8-Digit Zero-Knowledge Pairing & Mutual Trust**: One-time 8-digit pairing codes encrypted locally with **Argon2id + AES-256-GCM** before reaching the burn-after-read blind mailbox (`https://relay.finedesk.cc`, self-hostable via Cloudflare Workers or Docker).
- **Burn-After-Disconnect Temporary Assistance**: Share an 8-digit temporary invite without exposing your permanent host password; guest certificates auto-revoke upon disconnect.
- **Dual-Pane Bidirectional File Manager**: Browse remote drives/directories directly with zero file-size or item-count caps, streaming ZIP64 folder transfer, and SHA256 integrity checks.
- **Native Mic Passthrough & Bidirectional Clipboard**: Client WASAPI capture to host VB-CABLE virtual microphone (auto-on on connect, auto-off on disconnect) + `Ctrl+C ⇄ Ctrl+V` clipboard sync + P2P chat.
- **Slim Light-Mode Overlay Bar**: Dynamic 1–6 monitor switching, window/fullscreen toggle, mic toggle, file/chat shortcuts, and 1-click disconnect.
- **Office-Ready Unattended Guard**: Native system tray residency, HKCU silent boot autostart (`--minimized`), Tailscale unattended service auto-recovery, host auto-mute via Sunshine `virtual_sink`, and upgrade-proof `%APPDATA%\FineDesk\` config persistence.

---

## Quick Start Video Guide (v1.1 · 2 min, 6 Steps)

https://github.com/user-attachments/assets/2390aaf8-9b37-4e4b-a063-3d782df72f0b

> Watch the 1080p 60fps stream at [finedesk.cc/#guide](https://finedesk.cc/#guide) or download the 60fps master file from Releases: [FineDesk-Guide-v1.1-zh.mp4](https://github.com/FineDesk/FineDesk/releases/download/v0.1.0/FineDesk-Guide-v1.1-zh.mp4) *(Chinese narration with visual walkthrough)*.

---

## Download & Installation

Get the latest binaries from [GitHub Releases](https://github.com/FineDesk/FineDesk/releases) or [finedesk.cc](https://finedesk.cc):

- **`FineDesk_0.1.0_x64-setup.exe`**: Standard Windows NSIS installer with Desktop / Start Menu shortcuts and clean uninstall.
- **`FineDesk-v0.1.0-Windows-x64-Offline.zip`**: All-in-one offline archive bundling SHA256-verified official `Sunshine`, `Moonlight Portable`, and `Tailscale` installers.
- **`FineDesk-v0.1.0-Windows-x64-Portable.zip`**: Lightweight portable build (extract to a permanent folder before launching).

> **Windows SmartScreen Notice**: `v0.1.0` binaries are not yet code-signed with an EV certificate. If Windows Defender SmartScreen shows a warning, click **More info → Run anyway**, or verify checksums against `SHA256SUMS.txt` / build from source below.

---

## Build from Source

Prerequisites: Windows 10/11 x64, Node.js 20+, Rust Stable (MSVC), WebView2 Runtime.

```powershell
npm ci
cargo test --workspace
$env:FINEDESK_DEFAULT_RELAY_URL = "https://relay.finedesk.cc"
npm run build
npx tauri build --bundles nsis
```

---

## License & Upstream Attributions

FineDesk is licensed under **GPL-3.0-only**. See [`LICENSE`](./LICENSE) and [`THIRD_PARTY_NOTICES.md`](./THIRD_PARTY_NOTICES.md) for upstream attributions:
- [SunshineStream/Sunshine](https://github.com/SunshineStream/Sunshine) (`GPL-3.0`)
- [moonlight-stream/moonlight-qt](https://github.com/moonlight-stream/moonlight-qt) (`GPL-3.0`)
- [tailscale/tailscale](https://github.com/tailscale/tailscale) (`BSD-3-Clause`)
