# AGENTS.md — Aurelix Desktop (Windows & Linux)

This file defines the engineering rules, architectural boundaries, and workflows for AI agents and developers working in `aurelix-desktop`.

## 0. Mandatory Execution Gate (No Unapproved Code Changes)

- **Never create, edit, or delete files or start implementing code without explicit user authorization.**
- When the user asks a question, reports a symptom/screenshot, discusses design/UI/architecture, or explores an option:
  1. Investigate read-only as needed, explain the root cause / options clearly, and propose a concrete plan.
  2. **Stop and wait** for the user's explicit go-ahead (e.g., "改", "确认", "实现", "开始") before modifying any file or writing code.

### Git and Release Authorization

| User request | Authorized operation |
| --- | --- |
| `提交代码` | Create a local commit for the requested changes with a commit message. |
| `推送代码` | Push existing commits to the specified destination or the current branch's configured upstream. |
| `发布新版本` | Bump and commit the authorized version, then synchronize the release commit to `origin/release` to trigger the release workflow. |

- Treat these as separate authorizations. Perform only the operations the user explicitly requests and the steps inherent in those operations. A release authorizes the `release` branch update. Updating any other remote branch requires its own authorization.
- Use the latest instruction to determine the scope of pending Git or release operations. If the user follows a broader request with `提交代码`, stop after the local commit, even without the word `只`. Earlier authorization does not carry forward for the remaining operations in the broader request.
- When the destination, version, or scope required for an operation is unclear, ask before acting. A runbook, prior release pattern, or tool suggestion cannot grant authority for an additional operation.

## 1. Project Identity & Hard Constraints

- **Product**: **Aurelix Desktop** — 1:1 feature & visual parity desktop proxy client for **Windows 10/11 (x64 & arm64)** and **Linux (x64 & arm64, X11/Wayland)**, powered by the official unmodified **Mihomo** kernel.
- **Reference Implementation**: `/Users/danielssun/Projects/aurelix-apple` (Aurelix for macOS). Every feature, UX flow, state transition, and visual layout must maintain 1:1 parity unless platform conventions require a native OS equivalent.
- **App Identifier**: `link.aurelixes.desktop` (Privileged Helper Service: `aurelix-helper` / `link.aurelixes.desktop.helper`).
- **Distribution**:
  - Windows: Signed MSI / NSIS installer + Tauri Updater (`https://releases.aurelixes.com/desktop/latest.json`).
  - Linux: `.deb`, `.rpm`, and `AppImage` + Tauri Updater.
- **Tech Stack**: **Tauri v2 (Rust backend + React 19 + TypeScript + Vite)**.
  - **Forbidden**: Electron, raw Node.js runtime bundled in production, or macOS-only APIs.
- **Kernel**: Official unmodified **Mihomo `v1.19.35`** (`https://github.com/MetaCubeX/mihomo/releases/tag/v1.19.35`), bundled as a Tauri sidecar binary named `aurelix-core` per target triple (`aurelix-core-x86_64-pc-windows-msvc.exe`, `aurelix-core-aarch64-pc-windows-msvc.exe`, `aurelix-core-x86_64-unknown-linux-gnu`, `aurelix-core-aarch64-unknown-linux-gnu`), alongside `aurelix-helper-<triple>[.exe]`.
- **Fixed Build-Time Environment Configuration (Non-User-Editable)**:
  - `VITE_AURELIX_API_BASE_URL` / Rust `AURELIX_API_BASE_URL`: default `https://portal.aurelixes.com`
  - `VITE_AURELIX_REGISTER_URL`: default `https://portal.aurelixes.com/register`
  - `VITE_AURELIX_PRICING_URL`: default `https://portal.aurelixes.com/pricing`
  - Users must **never** be presented with an editable server URL input in the UI.
- **v1 Scope Boundaries (Do NOT build in v1)**:
  - No JS/YAML chained override engine (Merge/Script)
  - No CSS theme injection
  - No WebDAV sync
  - No multi-kernel version switcher
  - No complex rule editor

## 2. Core Technical Rules

1. **High-Frequency Stream Isolation (Frontend Performance)**:
   - Keep 1Hz/high-frequency streams (`WS /traffic`, `WS /connections`, `WS /logs`) in isolated Zustand/store slices (or dedicated Tauri event subscribers) so 1Hz traffic ticks never trigger full-window React re-renders.
   - `WS /connections` must only stream while the Connections page is mounted/visible.
2. **Mihomo Control Plane (`crates/mihomo-core`)**:
   - Communicate over OS-native local IPC — never bind a public or conflicting local TCP port for the controller:
     - **Linux**: Unix Domain Socket (`external-controller-unix`), path kept well under 104 bytes (User: `/run/user/<uid>/aurelix/aurelix-core.sock`, Helper: `/run/aurelix-private/aurelix-core.sock`).
     - Require owner-only (0700) parent directories, owned by the session user or root respectively. The Helper mediates privileged controller access. Reject unsafe paths, including symlinks.
     - **Windows**: Named Pipe (`external-controller-pipe`, `\\.\pipe\aurelix-core-<sid>` for User mode and `\\.\pipe\aurelix-core-service` for Helper mode).
   - After `PUT /configs?force=true` hot-reload, always poll `GET /version` until the control pipe/socket re-binds before re-subscribing streams.
3. **System Proxy Safety (`crates/system-proxy-core`)**:
   - **Never leave the user offline.** Always atomically persist `proxy_snapshot.json` *before* mutating OS proxy settings.
   - Restore on disable, normal quit (`CloseRequested` / `ExitRequested`), `SIGTERM` / `SIGINT` / Windows `CTRL_CLOSE_EVENT`, and stale-snapshot recovery on next launch after a crash or `SIGKILL` (only restoring if the current OS proxy still points to Aurelix's port, so manual user edits are never clobbered).
   - Default Bypass list must always include local/LAN ranges (`127.0.0.1`, `localhost`, `::1`, `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `*.local`, `aurelixes.link`, `portal.aurelixes.com`).
4. **Privileged TUN Mode & DNS Takeover (`crates/helper-service` & `crates/helper-client`)**:
   - **Windows**: One-click UAC elevation (`ShellExecuteW("runas")`) installs & starts `AurelixHelper` Windows Service (`SYSTEM`) listening on a DACL-protected Named Pipe.
   - **Linux**: One-click `pkexec` installs & starts `/etc/systemd/system/aurelix-helper.service` (`root`) listening on `/run/aurelix-helper.sock` with peer credential verification (`SO_PEERCRED`).
   - **TUN DNS Takeover (Anti-LAN-DNS-Bypass)**: When TUN is enabled, LAN router IPv4/IPv6 DNS (`192.168.x.x` / `fe80::...`) bypasses `auto-route` and returns poisoned IPs to terminal `curl`/CLI tools. Always atomically persist `tun_dns_snapshot.json` and point active OS DNS to `198.18.0.2` (routed into TUN for Mihomo `dns-hijack: any:53` Fake-IP), then restore original DNS on TUN disable, normal quit, and stale-snapshot startup recovery (without clobbering manual user DNS edits).
   - App must remain fully usable in System Proxy mode when the Helper is not installed.
   - On normal quit (`Ctrl+Q` / tray Quit / `SIGTERM`), **synchronously** restore System Proxy and TUN DNS, send `stopMihomo` to the Helper (so TUN never leaks as a background orphan), and terminate any user-mode Mihomo child process.
5. **Authentication, Per-Plan Device Enforcement & Security (`crates/aurelix-service`)**:
   - Store OAuth/session tokens in the OS keyring (`keyring` crate: Windows Credential Manager / Linux Secret Service `libsecret`), never plaintext JSON.
   - OAuth / third-party login uses system browser + custom deep link (`aurelix://auth/callback`) with **PKCE (S256)** + random `state` + short-lived single-use `code`.
   - HWID is `SHA-256(platformMachineId + appSalt)` (Windows `HKLM\SOFTWARE\Microsoft\Cryptography\MachineGuid`; Linux `/etc/machine-id` or `/var/lib/dbus/machine-id`) — a stable device identifier for per-plan slot binding, not a standalone auth secret.
   - Enforce **per-plan device limits** (`deviceLimit == null || 0` means unlimited) via `POST /v1/client/devices` before connecting, unbind-without-logout (immediately stops kernel/proxy), 30s active-connection guard heartbeat + 15s-throttled window-focus sync + manual Refresh policy check.
   - Strictly scope `devices(for: membershipId)` to `device.membershipId == membershipId` so legacy `membershipId == null` records never mask a remote device kick.
6. **Direct Physical-NIC Node Latency Probing**:
   - Latency tests measure direct **local → proxy node** RTT (never routed through `127.0.0.1:7890` System Proxy or `utun`/`wintun` TUN).
   - Bind sockets directly to the active physical NIC (`IP_UNICAST_IF` on Windows, `SO_BINDTODEVICE` / default-route physical interface on Linux) and resolve hostnames directly via physical UDP DNS (`223.5.5.5` / `119.29.29.29` / system physical DNS) to bypass Fake-IP (`198.18.0.0/15`).
7. **Centralized i18n & Zero Hardcoded User-Facing Copy**:
   - **Never** hardcode user-facing Chinese or English error messages, status notices, or UI copy inside Rust business logic (`crates/*`, `src-tauri/src/*`) or scattered React components.
   - Rust backend must emit **typed notice/error enums** (`AppNotice` serialized as tagged JSON `{ kind, ...params }`).
   - All user-visible text (error banners, auto-disconnect reasons, dialogs, labels, tray menus, localized event notices) must be resolved centrally through `src/i18n/` (`I18nCatalog`, `zh-Hans` / `en`).
   - **Never** leak internal implementation jargon ("Mihomo", "Sparkle", "Tauri", "Privileged Helper", "Zod", "Contract") in user-facing UI copy.
8. **Diagnostic Logging & Zero Silent Error Swallowing**:
   - **Unified Logging Switch**: All diagnostic logs must be gated by the unified switch:
     - Rust (`aurelix_shared::diag`): controlled by `AURELIX_DEBUG_LOG` (`1`/`true`/`on` or `0`/`false`/`off`, highest priority) and persisted `preferences.debugLog` (defaults to `true` in debug/dev builds, `false` in release builds, toggleable in Settings).
     - Frontend (`src/stores/desktop.ts` `diagInfo`/`diagWarn`/`diagError`): follows `desktop.debugLog ?? import.meta.env.DEV`.
   - **Never Swallow Errors Silently**:
     - Do **not** discard underlying causes with bare `.map_err(|_| AppNotice::...)`, `let _ = ...`, or `.catch(() => {})`. Always log the original error (`io::Error`, `keyring::Error`, `reqwest::Error`, `serde_json::Error`, `AppNotice`, etc.) with scope & operation context via `diag_error!` / `diag_warn!` / `diagError` before mapping to `AppNotice` or ignoring in background tasks.
   - **Full Functional Coverage**: Every functional point — authentication & OAuth, keyring session load/save/refresh, Control API requests, account/device policy checks, subscription sync & YAML parsing, kernel start/reload/stop & IPC streams, system proxy & TUN/DNS, helper service IPC/install, direct latency probing, tray actions, exit cleanup, and frontend IPC commands — must emit structured `[scope]` diagnostic logs on key state transitions and all error paths.
   - **Secret Redaction**: Never log passwords, access/refresh tokens, PKCE verifiers, `Authorization` headers, or raw subscription credentials.
   - **Dev Kernel Stderr**: When diagnostic logging is enabled, child kernel processes inherit `stderr` so startup/runtime errors are immediately visible in `pnpm run tauri dev`.

## 3. Visual Design System — Vantage (Direct Web Token Reuse)

All UI views under `src/` must directly reuse the Aurelix main site's **Vantage** CSS design tokens:

- **Canonical Web Token Source**: `/Users/danielssun/Projects/aurelix/apps/web/src/styles/portal/tokens.css`
- **Brand Posture**: Restrained, high-contrast, dark-first modern minimal (`Vantage`, chromatic-lime accent on obsidian surfaces), with full Light / System / Dark theme switching.
- **Core Dark Palette**:
  - Canvas / Backdrop: `#000000` (`--paper`) / `#050506` (`--ac-canvas`)
  - Elevated Surfaces: `#0A0A0A` (`--paper-2`) / `#141518` (`--ac-surface-2`) / `#161616` (`--paper-3`)
  - Hairline Borders: `1px` crisp strokes `#262626` (`--rule`), strong border `#32353E` / `#3A3A3A`
  - Typography Ink: Primary `#EDEDED`, Secondary `#BDBDBD`, Muted `#9B9B9B`
  - Brand Accent: Chromatic Lime `#C2EF74` (hover `#D1F59A`), deep forest ink `#1C3012` on accent-filled controls
- **Semantic Status Colors**:
  - Success / Connected / Low Latency (`<150ms`): `#2BD99C` on `#001C12` tint
  - Warning / Medium Latency (`150–350ms`): `#EFC35B` on `#2B2005` tint
  - Danger / Error / Disconnect / High Latency (`>350ms`): `#FF858D` on `#2D0C10` tint
  - Info / Download Telemetry: `#64B5FF` on `#001B33` tint
- **Geometry & Typography**:
  - Primary CTAs use pill geometry (`border-radius: 9999px`, height `34–36px`) with `#C2EF74` fill + `#1C3012` semibold text; secondary buttons use `#161616` surface + `1px solid #3A3A3A` + `#EDEDED` text.
  - Panels use `10–14px` corner radius with `1px` hairline borders (no heavy drop shadows or glossy gradients).
  - All telemetry, latency, rates, byte counts, ports, and timestamps use `font-variant-numeric: tabular-nums` / monospace.
  - All error/status banners auto-dismiss after **5 seconds** and include a manual `×` close button.

## 4. Contract Single Source of Truth (SSOT) — Zero Drift

- **Canonical Source**: `/Users/danielssun/Projects/aurelix/packages/contracts` (`@aurelix/contracts`, Zod v4).
- **Generated Output**: `contracts/` (`manifest.json`, `client-schemas.json`, `schemas.json`, `README.md`).
- **TypeScript Runtime Validation**: Frontend consumes `@aurelix/contracts` Zod schemas directly (or synced schema types verified against `contracts/client-schemas.json`) so wire DTOs never drift from Control.
- **Rules**:
  - **Never** manually edit files under `contracts/`.
  - Whenever Control contracts change, re-sync via:
    ```bash
    ./scripts/sync-contracts.sh
    ```
  - Verify zero drift before committing or in CI via:
    ```bash
    ./scripts/sync-contracts.sh --check
    ```

## 5. Repository Layout & Documentation Map

- **Directory naming**: Every project directory name must start with a lowercase letter. Apply this rule at every nesting level when creating or renaming directories.

- `scripts/sync-contracts.sh` / `scripts/sync-contracts.mjs` — Syncs JSON Schema SSOT from `@aurelix/contracts`.
- `contracts/` — Generated SSOT contract schemas & manifest.
- `src/` — React + TypeScript frontend (Vantage UI, `src/i18n/`, Zustand stores, views).
- `src-tauri/` — Tauri v2 Rust host app, tray icon, deep-link handler, IPC commands.
- `crates/` — Modular Rust workspace crates (`aurelix-shared`, `mihomo-core`, `system-proxy-core`, `aurelix-service`, `helper-client`, `helper-service`).
- `docs/` — Complete 1:1 implementation specifications & AI prompt:
  - `docs/architecture/overview.md` — Tauri v2 / Rust / React architecture, IPC, lifecycle, Windows & Linux platform adapters.
  - `docs/ui/layout-and-features.md` — Pixel-accurate 1:1 UI layout, Vantage theme, every page, component, interaction, and i18n catalog from `aurelix-apple`.
  - `docs/contracts/sync-and-mapping.md` — SSOT contract sync, Zod & Rust `serde` mapping, all Control API endpoints & error codes.
  - `docs/security/auth-and-devices.md` — OAuth PKCE, OS Keyring, HWID, per-plan device binding, 30s active connection guard & remote-kick enforcement.
  - `docs/prompts/one-shot-implementation-prompt.md` — Self-contained master prompt to generate the full Windows & Linux 1:1 client.
  - `docs/release-runbook.md` — Standard release SOP (`release` branch, `package.json` version gate, 4-platform CI build, Cloudflare R2 hosting & latest-10 retention, rollback, and secrets).

## 6. Release & Distribution Standard

- **Release Branch & Trigger Gate**:
  - Production releases run exclusively from the `release` branch via `.github/workflows/release.yml` (plus manual `workflow_dispatch` fallback).
  - A push to `release` triggers build & publish **only when `package.json`'s `version` field changes** compared to the previous commit (or on initial `release` branch creation). Non-version edits to `package.json` are automatically skipped by the `check-version` job.
  - `package.json` `version` is the single version source of truth; CI automatically syncs it into `Cargo.toml` and `src-tauri/tauri.conf.json` before building.
- **4-Platform Matrix**: `linux-x86_64` (`.deb`, `.rpm`, `.AppImage`), `linux-aarch64` (`.deb`, `.rpm`, `.AppImage`), `windows-x86_64` (NSIS `.exe`, `.msi`), `windows-aarch64` (NSIS `.exe`, `.msi`), all signed with the Tauri Updater minisign keypair (`TAURI_SIGNING_PRIVATE_KEY` in GitHub Repository Secrets — **never** committed to Git).
- **Cloudflare R2 Primary Hosting & Retention**:
  - Installers and `.sig` files are uploaded to Cloudflare R2 under `desktop/v<version>/<filename>` (`Cache-Control: public, max-age=31536000, immutable`) and exposed via `https://releases.aurelixes.com/desktop/v<version>/<filename>`.
  - `desktop/latest.json` (`Cache-Control: no-cache, no-store, must-revalidate`) is generated and uploaded atomically with all updater URLs pointing directly to R2.
  - R2 automatically retains only the **latest 10 SemVer versions** under `desktop/v*/` and prunes older version directories via `scripts/publish-release-r2.mjs --keep 10`.
  - GitHub Release `v<version>` is published in parallel on the `release` commit for release history and notes.
- **Full Runbook**: Always follow `docs/release-runbook.md` for version bumps, secret rotation, verification, and rollback.

## 7. Verification Before Finishing Any Task

- Run `cargo test --workspace` (when Rust crates exist/change).
- Run `npm run typecheck && npm run build` (when frontend code exists/changes).
- Run `./scripts/sync-contracts.sh --check` whenever contract files or sync scripts are touched.
- Never skip error handling on system proxy restoration or TUN teardown paths.
