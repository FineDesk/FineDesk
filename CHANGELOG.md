# Changelog

All notable changes to **FineDesk** are documented in this file.

## [0.2.0] - 2026-12-08

### Added
- **All-in-One System-Wide Offline Installer (`perMachine` NSIS)**:
  - `FineDesk_0.2.0_x64-setup.exe` now embeds SHA-256 locked official open-source upstream engines (`Sunshine`, `Moonlight Portable`, `Tailscale`), automatically installs missing engines on `POSTINSTALL` without interrupting existing running services, and registers/starts `FineDeskService` (with clean pre-uninstall teardown).
  - Virtual microphone (`VB-CABLE`) remains an optional on-demand official download with pinned SHA-256 verification (not bundled in public releases to respect upstream redistribution terms).
- **Windows Session 0 Lock-Screen Auto-Start Guard (`FineDeskService`)**:
  - New Win32 SCM system service daemon (`--service`) that boots before Windows desktop login to guard `SunshineService`, `Tailscale --unattended`, and the `:47995` pairing/control & WoL listener while sitting on the lock screen.
  - Seamless non-admin tray UI takeover (`handover` + `5s` heartbeat via hardened `%PROGRAMDATA%\FineDesk\ipc` ACL and `GetFileAttributesW` reparse-point check) upon desktop login, with automatic Session 0 reclamation on exit or heartbeat timeout.
  - `%PROGRAMDATA%\FineDesk\service-state.json` protected with `SYSTEM + Administrators` DACL and `CRYPTPROTECT_LOCAL_MACHINE` DPAPI encryption.
- **Push Update Notification & One-Click Verified Auto-Updater**:
  - Proactive update modal & header badge (`UpdateModal`), startup + 6-hour zero-telemetry polling, in-app streaming download with progress, mandatory `https://` and dual SHA-256 verification (post-download + pre-install anti-TOCTOU).
  - Automatic fallback to `https://finedesk.cc/latest.json` (`schema_version: 1`) when GitHub Releases is unreachable, with strict anti-downgrade guard.
  - Portable install guard (`.portable` marker prevents blind NSIS overwrite + Zip-Slip protection), detached temporary elevated updater helper (prevents `$INSTDIR\finedesk-app.exe` self-lock / Restart Manager interruption during silent upgrade), and UAC `ShellExecuteW("runas")` launch for `perMachine` installers.
  - Added `website/latest.json` manifest, `scripts/generate-latest-manifest.ps1`, `scripts/build-release.ps1`, and `scripts/verify-release.ps1` (18-check release gate).
- **Wake-on-LAN (LAN Direct + Zero-Knowledge Relay Proxy) & BIOS/NIC Wizard**:
  - Persistent MAC address, subnet broadcast, and WoL port storage on paired device cards (automatically propagated via `FD-SHARE` pairing bundles with `wol_relay_enabled` on by default).
  - Standard 102-byte Magic Packet multi-NIC broadcast for LAN wakeup, plus cross-network proxy wakeup via built-in `https://relay.finedesk.cc` v1 blind mailbox (MAC-derived `slot_id` + AES-256-GCM encryption, `409 Conflict` duplicate guard, role anti-self-consumption, timestamp skew & `request_id` replay protection).
  - Built-in Windows BIOS/NIC Wake-on-LAN readiness probe & wizard (`WolWizardModal`) with one-click elevated disable of Windows Fast Startup (`HiberbootEnabled`).
- **Pairing, Streaming & Usability Upgrades**:
  - Permanent 8-digit code import automatically enables local host mode and establishes bidirectional mutual trust (temporary guest invites remain strictly one-way and zero-residue).
  - 2D dynamic bitrate matrix (`LAN / Cross-Network × Resolution × Quality Preset`), Moonlight `mdns=false` / `detectnetblocking=false` pre-configuration with firewall pre-authorization, and built-in default relay `https://relay.finedesk.cc`.
  - Unified UI terminology (`高级设置`), Sunshine first-boot credential warmup retries, and hardened local API timeouts (`25s` pin / `38s` cross-network pairing).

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
