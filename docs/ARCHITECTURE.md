# FineDesk Architecture Decision Records (V1)

## ADR-001: Desktop Stack — Tauri 2 + Rust (`windows-rs`) + React/TypeScript
- **Status**: Accepted (`2026-12-02`)
- **Context**:
  - `.NET 8` reached End of Support on `2026-11-10`; WPF is Windows-only and blocks Phase 2 macOS/Linux client support.
  - FineDesk needs small distribution size (< 10 MB excluding user-fetched upstream binaries), commercial-grade UI, and first-class Win32 API access.
- **Decision**:
  - Use **Tauri v2 (`2.13.x`)** with a decoupled Rust core workspace crate (`crates/finedesk-core`) and a dual-entry React + Vite + Tailwind CSS v4 frontend (`main-app` and `overlay-app`).
  - Isolate all Windows native API calls under `crates/finedesk-core/src/platform/windows/` behind cross-platform traits.

## ADR-002: Least-Privilege Execution & Single-Binary Self-Elevation
- **Status**: Accepted (`2026-12-02`)
- **Decision**:
  - `FineDesk.exe` runs as `asInvoker` by default so Laptop Client launches never trigger UAC and share UIPI integrity level with non-elevated `Moonlight.exe`.
  - Privileged Office Host operations (installing MSI, writing `C:\Program Files\Sunshine\config\sunshine.conf`, restarting `SunshineService`, adding `100.64.0.0/10`-scoped RDP firewall rules) execute via `ShellExecuteW("runas")` invoking `FineDesk.exe --elevated-apply <plan.json>`.

## ADR-003: Top 1px Auto-Hide Overlay Bar Over Borderless Fullscreen
- **Status**: Accepted for M0 Verification (`2026-12-02`)
- **Decision**:
  - Launch Moonlight in borderless fullscreen (`windowmode=1`) via CLI `stream` with `WorkingDirectory` bound to the portable folder (ensuring `portable.dat` discovery).
  - Create a lightweight dedicated `overlay` Tauri window on stream start (destroyed on stream exit), apply `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` on Windows so clicks never steal focus, and dynamically toggle cursor pass-through when hovering the top-center `1px` trigger zone.

## Mapping of the 8 Hard-Won Rules (`PROJECT_SEED.md`) to Modules
1. **1:1 Pixel Alignment (`windowmode=1` + `gameopts=true` + `dd_*`)** -> `engines/negotiator.rs`, `engines/sunshine.rs`, `engines/moonlight.rs`
2. **Refresh Rate Ceiling Guard (`Error 1610` prevention)** -> `platform/windows/display.rs` + `engines/negotiator.rs`
3. **Dual-End GPU Codec Matrix (Block AV1 on Turing/older, force HEVC 4:4:4)** -> `platform/windows/gpu.rs` + `engines/negotiator.rs`
4. **Sunshine Service Real Parent Config Path & 25s Port Health Poll** -> `platform/windows/service.rs` + `engines/sunshine.rs`
5. **Clash/Mihomo/MESL TUN & Fake-IP Evasion** -> `platform/windows/proxy.rs`
6. **Moonlight Portable INI Contract & `WorkingDirectory` Binding** -> `engines/moonlight.rs`
7. **Native Win32 UAC / No `.bat` / No Force-Kill `TermService`** -> `platform/windows/uac.rs` + `platform/windows/firewall.rs`
8. **Top-Edge Invisible Overlay + One-Click Monitor Switch & Safe Quit** -> `platform/windows/overlay_win32.rs` + `src-tauri/src/overlay_manager.rs` + `src/overlay-app/`
