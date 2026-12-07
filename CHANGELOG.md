# Changelog

All notable changes to **FineDesk** are documented in this file.

## [0.2.0] - 2026-12-07

### Added
- **Windows Session 0 Lock-Screen Auto-Start Guard (`FineDeskService`)**:
  - New Win32 SCM system service daemon (`--service`) that boots before Windows desktop login to guard `SunshineService`, `Tailscale --unattended`, and the `:47995` pairing/control & WoL listener while sitting on the lock screen.
  - Seamless tray UI takeover (`handover` + `5s` heartbeat) upon desktop login, with automatic Session 0 reclamation on exit or heartbeat timeout.
  - Least-privilege `asInvoker` installer preserved; one-click in-app UAC elevation (`ShellExecuteW("runas")`) to install/start/stop/remove the service, with `SYSTEM + Administrators` DACL and `CRYPTPROTECT_LOCAL_MACHINE` DPAPI protection for `%PROGRAMDATA%\FineDesk\service-state.json`.
- **Push Update Notification & One-Click Verified Auto-Updater**:
  - Proactive update banner/modal & badge (`UpdateModal`), in-app installer download with progress, mandatory `https://` and dual SHA-256 verification (post-download + pre-install anti-TOCTOU).
  - Automatic fallback to `https://finedesk.cc/latest.json` (`schema_version: 1`) when GitHub Releases is unreachable, with anti-downgrade guard.
  - Portable install guard (`.portable` marker prevents blind NSIS overwrite + Zip-Slip protection) and UAC `--elevated-apply` stop-service -> upgrade -> restart-service flow when `FineDeskService` is installed.
  - Added `website/latest.json` manifest and `scripts/generate-latest-manifest.ps1`.
- **Wake-on-LAN (LAN Direct + Zero-Knowledge Relay Proxy) & BIOS/NIC Wizard**:
  - Persistent MAC address, subnet broadcast, and WoL port storage on paired device cards (automatically propagated via `FD-SHARE` pairing bundles with `wol_relay_enabled` on by default).
  - Standard 102-byte Magic Packet multi-NIC broadcast for LAN wakeup, plus cross-network proxy wakeup via existing `https://relay.finedesk.cc` v1 blind mailbox (MAC-derived `slot_id` + AES-256-GCM encryption, `409 Conflict` duplicate guard, role anti-self-consumption, timestamp skew & `request_id` replay protection).
  - Built-in Windows BIOS/NIC Wake-on-LAN readiness probe & wizard (`WolWizardModal`) with one-click elevated disable of Windows Fast Startup (`HiberbootEnabled`).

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
