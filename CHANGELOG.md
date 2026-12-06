# Changelog

All notable changes to **FineDesk** are documented in this file.

## [0.1.0] - 2026-12-06

Initial open-source public release (`GPL-3.0-only`).

### Added
- **HEVC 4:4:4 @ 120Hz 1:1 Remote Streaming**: Automatic refresh-rate clamping (`Error 1610` protection), GPU capability detection (AV1 safety guard), 3 bitrate presets (`15 / 35 / 90 Mbps`), and automatic fallback negotiation.
- **8-Digit Zero-Knowledge Pairing & Bidirectional Mutual Trust**: Argon2id + AES-256-GCM end-to-end encrypted blind mailbox (`https://relay.finedesk.cc` default, self-hostable via Cloudflare Workers or Docker) with 5-minute TTL and burn-after-read semantics.
- **Zero-Residue Temporary Assistance**: 8-digit temporary invite codes that never expose the host's permanent access password and automatically revoke guest certificates on disconnect.
- **Dual-Pane Bidirectional File Manager**: Direct remote directory browsing, unlimited file/folder upload & download, ZIP64 streaming archive transfer, and end-to-end SHA256 verification.
- **Native Virtual Microphone Passthrough & Bidirectional Clipboard**: Client WASAPI capture to host VB-CABLE playback (auto-enable on connect, auto-disable on disconnect), `Ctrl+C ⇄ Ctrl+V` clipboard sync, and P2P chat drawer.
- **Slim Light-Mode Overlay Bar**: Dynamic 1–6 monitor switcher, fullscreen/windowed toggle, mic mute HUD, quick disconnect, and native Win32 topmost tracking.
- **Office Guard & Unattended Reliability**:
  - Native Windows system tray residency & HKCU silent boot autostart (`--minimized`) with Task Manager `StartupApproved\Run` self-heal and archive temp-dir guard.
  - Host auto-mute during remote sessions via Sunshine `virtual_sink` (automatic restore on disconnect).
  - Tailscale unattended service auto-resume (`0s / 4s / 8s / 12s` boot-race retries), automatic UAC service recovery, Windows Service crash auto-restart policy, and proactive 180-day Tailscale key-expiry warning.
  - Upgrade-proof `%APPDATA%\FineDesk\` config persistence with automatic non-destructive migration from legacy `finedesk-data\`, plus writable runtime directory fallback for read-only install directories.
- **Zero-Telemetry Update Checker**: Optional manual and silent startup check against public GitHub Releases with zero tracking headers.
- **Sanitized Diagnostics Export**: One-click ZIP diagnostics bundle that automatically redacts certificates, private keys, DPAPI secrets, and `tskey-*` auth keys.
