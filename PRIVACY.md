# Privacy Policy / 隐私声明

Last updated: 2026-12-06

FineDesk is an open-source (`GPL-3.0-only`), local-first remote desktop client designed with **zero telemetry** and **zero central account tracking**.

## 1. Zero Telemetry & Zero Analytics
- FineDesk does **not** collect usage analytics, crash telemetry, device fingerprints, hostnames, IP lists, clipboard contents, file names, or screen contents.
- There is no FineDesk user account system and no central subscription server.

## 2. Direct P2P Media & File Paths
- All remote desktop video/audio streams (Sunshine / Moonlight), virtual microphone PCM streams, clipboard sync, P2P chat, and dual-pane file transfers travel **directly between your own devices** over your local LAN or your own Tailscale WireGuard mesh network (BYON).
- FineDesk developers never see or relay your video stream, audio, clipboard, or files.

## 3. Zero-Knowledge 8-Digit Blind Mailbox (`relay.finedesk.cc`)
- Only when you explicitly generate or claim an **8-digit short code** does FineDesk contact the configured blind mailbox endpoint (default: `https://relay.finedesk.cc`, replaceable with your own self-hosted server).
- Before leaving your PC, the payload is encrypted locally using **Argon2id** key derivation + **AES-256-GCM** authenticated encryption. The mailbox server only receives a hashed slot ID and opaque ciphertext.
- Ciphertext entries expire automatically (default 5 minutes) and are **deleted immediately upon first successful retrieval (burn-after-read)**.
- Standard infrastructure logs (such as Cloudflare edge IP rate-limiting counters) are used strictly to prevent abuse (`GET`/`PUT` rate limits).

## 4. Local Data & Credential Storage
- Tiny configuration JSON files (`devices.json`, `host-pairing.json`, `peer-secrets.json`, `chat-history.json`, `relay-config.json`, `client-prefs.json`) are stored locally under `%APPDATA%\FineDesk\` (or `<exe_dir>\finedesk-data\` if a `.portable` marker file is present).
- Sensitive peer passwords and host credentials are encrypted on disk using **Windows DPAPI** bound to your current Windows user profile.
- The built-in diagnostics export tool automatically redacts Moonlight certificates, private keys, access passwords, and `tskey-*` keys before writing any ZIP file.

## 5. Public Update Checks & Upstream Component Downloads
- FineDesk makes a simple read-only HTTPS GET request to GitHub's public `releases/latest` API (`https://api.github.com/repos/FineDesk/FineDesk/releases/latest`) to check whether a newer release exists. No device ID or personal metadata is sent.
- When you trigger component installation, FineDesk downloads verified upstream installers directly from official release URLs pinned by SHA256 in [`manifests/upstream-lock.json`](./manifests/upstream-lock.json).
