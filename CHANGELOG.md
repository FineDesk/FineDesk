# Changelog

All notable changes to **FineDesk** are documented in this file.

## [0.2.4] - 2026-12-09

### Fixed
- **Zero-Friction New-User Onboarding & Out-of-the-Box Host Readiness**:
  - `POSTINSTALL` (`--install-service-silent`) now strictly verifies the real Windows SCM `SunshineService` registration (`is_sunshine_service_registered`) instead of being fooled by leftover `sunshine.conf` / binaries from prior installs.
  - Added 4x retry backoff on Windows Installer busy code `1618`, automatic `install-service.bat` + `add-firewall-rule.bat` fallback registration if MSI skips `CA_SunshineInstallSilent`, persistent diagnostic output at `%TEMP%\finedesk_postinstall_last.json`, and unconditional TCP `47995` firewall rule application.
  - Extended first-boot background Sunshine DPAPI auto-binding window from 6s (`4 × 1.5s`) to **60s (`30 × 2s`)** so freshly installed Sunshine completes its 15–25s GPU encoder probe and binds automatically with zero user clicks.
  - Added smooth blue pulsing warmup indicator + 3s auto-polling (`hostWarmingUp`) and `runPreflight()` refresh on `host://pairing-updated` so brand-new installs flip to green automatically.
  - Surfaced direct inline one-click action buttons (**「一键开启被控」 / 「一键绑定授权」 / 「一键放行端口」**) right on the main bottom status bar and the Sunshine diagnostics card, and removed obsolete `"被控端部署向导"` copy.

## [0.2.3] - 2026-12-09

### Fixed
- **Fast Domestic CDN Priority & Anti-Stall Auto-Failover for One-Click Updates**:
  - `check_update_with_fallback` now queries GitHub Releases (capped at 4s) and `https://finedesk.cc/latest.json` in parallel, and automatically promotes the verified accelerated CDN URL (`https://dl.finedesk.cc/...`) ahead of GitHub direct download links whenever both sources match on version and SHA-256 — fixing the China issue where `api.github.com` responded but `release-assets.githubusercontent.com` stalled.
  - Added a 15-second per-chunk and response-header stall timeout (`DOWNLOAD_CHUNK_STALL_TIMEOUT_SECS = 15`) inside `download_and_verify_update`, so any stalled mirror immediately fails over to the next candidate URL instead of hanging for 5 minutes.
  - Updated the error modal manual fallback button to open `https://finedesk.cc/#download` (domestic reachable).

## [0.2.2] - 2026-12-09

### Fixed
- **Automatic Main Window Relaunch After One-Click Update**:
  - Updated the elevated updater helper (`uac.rs`) to relaunch the newly installed FineDesk main window visibly (without `--minimized`, with explicit `SW_SHOWNORMAL` startup info) instead of silently collapsing into the system tray.
  - Unified the non-service update path (`launch_direct_installer`) onto the same detached `%TEMP%` elevated updater helper so both service and non-service installations cleanly wait for exit, upgrade silently without Restart Manager self-lock, and automatically pop open the new main window.
  - Added a one-time 90-second post-install auto-show marker (`.last-install-ts` written during `POSTINSTALL`, consumed per-user in `%APPDATA%\FineDesk\.last-shown-install-ts`, and cleaned on uninstall) so upgrading directly from `v0.2.1` to `v0.2.2` also immediately opens the new main window while preserving silent `--minimized` Windows boot autostart.

## [0.2.1] - 2026-12-09

### Added
- **Multi-Monitor Resolution Auto-Sync & Auto-Restore on Disconnect**:
  - Switching to secondary monitors (Monitor 2–6) via the floating overlay bar now sends an authenticated `/v1/display-sync` request to temporarily match the secondary display to the active stream resolution (e.g., `1920x1080`) at the highest supported refresh rate `<= target_fps`, without writing to the Windows registry (`dwflags = 0`) and while adjusting adjacent monitor coordinates to prevent cursor gaps.
  - Primary monitor remains managed by Sunshine's own Display Device lifecycle (zero conflict).
  - Modified secondary displays automatically restore to their original resolution, refresh rate, and position immediately on `/v1/session-close`, on host-side 3-second stream-idle detection, or on clean app exit.

### Fixed
- **4-Digit PIN Fallback Deadlock**: Clicking「获取 4 位配对码」when `:47995` is unreachable now checks only Sunshine `:47989` and launches the native 4-digit PIN fallback with background pairing completion instead of erroneously failing on `:47995`.
- **Host Firewall Readiness Indicator & Actionable Error Messages**:
  - Bottom status bar no longer displays a misleading green "ready" dot when TCP `47995` firewall rule is missing or Tailscale-only in LAN mode, and surfaces a one-click「一键放行端口」button.
  - Connection preflight now clearly differentiates between unreachable LAN hosts (AP isolation / proxy TUN hijack) and blocked `47995` firewall rules.
- **Website Deployment Branch Guard**: `scripts/publish-website.ps1` now explicitly deploys to production branch `--branch main` and inspects `wrangler whoami` text instead of exit code alone.

### Changed
- **Single Official All-in-One Installer Policy**: Removed redundant `Offline.zip` and `Portable.zip` bundles from `build-release.ps1`, `verify-release.ps1`, GitHub Releases, and `https://finedesk.cc` — shipping one verified `FineDesk_<ver>_x64-setup.exe` with built-in open-source engines, firewall setup, lock-screen daemon, and one-click SHA-256 auto-updates.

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
