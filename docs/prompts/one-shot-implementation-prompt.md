# One-Shot Implementation Prompt — Aurelix Desktop (Windows & Linux 1:1 Parity)

> Paste the prompt below in a fresh AI coding session inside `/Users/danielssun/Projects/aurelix-desktop` to implement the complete Windows & Linux desktop client with 1:1 parity to `aurelix-apple`.

---

```markdown
You are building **Aurelix Desktop** (`aurelix-desktop`) — a production-grade **Windows 10/11 & Linux** desktop proxy client built with **Tauri v2 (Rust + React 19 + TypeScript + Vite)** that achieves **1:1 functional, behavioral, and visual parity** with the macOS reference app at `/Users/danielssun/Projects/aurelix-apple`.

## Mandatory Reading Before Writing Any Code
Read all files in this repository first:
1. `AGENTS.md` (engineering rules, hard constraints, zero hardcoded copy rule, Vantage design tokens, SSOT rules)
2. `contracts/manifest.json` and `contracts/client-schemas.json` (generated SSOT from `@aurelix/contracts`)
3. `docs/architecture/overview.md`
4. `docs/ui/layout-and-features.md`
5. `docs/contracts/sync-and-mapping.md`
6. `docs/security/auth-and-devices.md`
7. Canonical web Vantage CSS tokens: `/Users/danielssun/Projects/aurelix/apps/web/src/styles/portal/tokens.css`
8. Canonical macOS reference (consult whenever any micro-interaction, i18n string, or edge case needs exact parity): `/Users/danielssun/Projects/aurelix-apple`

## Hard Architectural & Product Constraints
1. **Stack**: Tauri v2 + modular Rust workspace (`crates/*` + `src-tauri/`) + React 19 + TypeScript + Vite + Zustand.
2. **Kernel**: Official unmodified **Mihomo `v1.19.35`** bundled as Tauri sidecars (`scripts/fetch-mihomo.sh`).
3. **Zero Contract Drift**:
   - Keep `scripts/sync-contracts.sh --check` passing at all times.
   - Validate Control API responses in TypeScript against `@aurelix/contracts` Zod schemas (or generated types strictly matched to `contracts/client-schemas.json`) and in Rust with `serde` DTOs having `#[serde(other)] Unknown` fallbacks on all enums.
4. **Direct Vantage Token Reuse**:
   - Import/sync `/Users/danielssun/Projects/aurelix/apps/web/src/styles/portal/tokens.css` into `src/styles/vantage-tokens.css` and implement full `Dark` / `System` / `Light` theme support.
5. **Fixed Build-Time Endpoints** (no editable server input in UI):
   - `AURELIX_API_BASE_URL` = `https://portal.aurelixes.com`
   - `AURELIX_REGISTER_URL` = `https://portal.aurelixes.com/register`
   - `AURELIX_PRICING_URL` = `https://portal.aurelixes.com/pricing`
6. **Zero Hardcoded User-Facing Copy in Business Logic**:
   - Rust backend emits ONLY typed `AppNotice` enum variants over IPC.
   - React resolves ALL user-visible text (labels, banners, dialogs, tray menu, auto-disconnect notices) via `src/i18n/catalog.ts` in both `zh-Hans` and `en`.
   - Never expose internal implementation words (`Mihomo`, `Tauri`, `Privileged Helper`, `Named Pipe`, `UDS`, `Zod`, `Contract`) to end users.

## Complete Implementation Checklist (Execute in Order)

### Phase 1 — Project Scaffold & Rust Workspace Crates
1. Initialize Tauri v2 + Vite + React 19 + TypeScript project (`package.json`, `tsconfig.json`, `vite.config.ts`, `Cargo.toml` workspace, `src-tauri/tauri.conf.json` with `tauri-plugin-single-instance`, `tauri-plugin-deep-link` for `aurelix://`, `tauri-plugin-autostart`, `tauri-plugin-updater`, `tauri-plugin-shell`, `tauri-plugin-clipboard-manager`).
2. Create `scripts/fetch-mihomo.sh` to download official Mihomo `v1.19.35` sidecar binaries for Windows (`x86_64`, `aarch64`) and Linux (`x86_64`, `aarch64`).
3. Implement `crates/aurelix-shared`:
   - `AppPaths`, `CoreLifecycleState`, `ProxyMode`, `HelperDaemonInstallState`, `AppNotice` (all 28 variants), `ProxyRegionFlag` (exact Chinese/English/ISO flag detection parity + unit tests).
4. Implement `crates/mihomo-core`:
   - `MihomoConfigBuilder` (rejects empty/HTML, injects runtime header with Linux `external-controller-unix` / Windows `external-controller-pipe`, injects `tun:` + `dns:` + `tcp://any:53` when TUN enabled).
   - `MihomoClient` (REST + WebSocket `/traffic`, `/connections`, `/logs` over Linux UDS and Windows Named Pipe; hot-reload readiness polling `GET /version`).
   - `MihomoProcessManager` (spawn, graceful stop, orphan PID cleanup).
   - `MihomoYAMLProxyParser` (offline node/group extraction for Proxies page when disconnected).
   - `DirectNodeLatencyProber` (binds sockets directly to active physical NIC via `IP_UNICAST_IF` on Windows / `SO_BINDTODEVICE` on Linux + direct physical UDP DNS `223.5.5.5`/`119.29.29.29` to bypass System Proxy, TUN, and Fake-IP).
5. Implement `crates/system-proxy-core`:
   - Atomic `proxy_snapshot.json` persistence before mutation + atomic `tun_dns_snapshot.json` for TUN DNS takeover (`198.18.0.2`) so LAN/IPv6 router DNS never bypasses Mihomo `dns-hijack: any:53` (preventing terminal `curl` DNS poisoning / TLS reset).
   - Windows adapter (`HKCU\...\Internet Settings` + `InternetSetOptionW` refresh + DNS takeover/restore) & Linux adapter (GNOME `gsettings`, KDE `kwriteconfig5`/`kwriteconfig6` + `resolvectl` / `/etc/resolv.conf` TUN DNS takeover/restore).
   - Default bypass list (`127.0.0.1`, `localhost`, `::1`, LAN CIDRs, `*.local`, `aurelixes.link`, `portal.aurelixes.com`).
   - Safe stale-snapshot recovery on launch for both System Proxy and TUN DNS (never clobbers user-modified proxy or DNS).
6. Implement `crates/aurelix-service`:
   - `AurelixApi` trait + `LiveAurelixApi` + `LocalDevAurelixApi` mock.
   - `AuthSessionManager`: OS keyring (`keyring` crate), OAuth PKCE (S256) + `state` verification, serialized Refresh Token Rotation, `TOKEN_REUSE_DETECTED` handling.
   - `HwidProvider`: `SHA-256(machineId + appSalt)` (Windows `MachineGuid`, Linux `/etc/machine-id`).
   - `ProfileManager`: ETag / `If-None-Match` (`304 Not Modified`), `Subscription-Userinfo` parsing, YAML validation.
7. Implement `crates/helper-service` & `crates/helper-client`:
   - Standalone `aurelix-helper` privileged daemon speaking newline-delimited JSON over Windows Named Pipe (DACL-protected) / Linux UDS `/run/aurelix-helper.sock` (`SO_PEERCRED`-verified).
   - `HelperServiceManager`: one-click UAC (`ShellExecuteW("runas")`) Windows Service install/uninstall & one-click `pkexec` Linux `systemd` service install/uninstall.
   - `PrivilegedHelperClient::stop_mihomo_synchronously` (1s timeout) for clean exit teardown.

### Phase 2 — Tauri Host, Lifecycle Guard & Exit Safety (`src-tauri/`)
1. Wire all Tauri IPC commands and typed event streams (`traffic-tick`, `connections-tick`, `log-entry`, `state-changed`, `deep-link-auth`).
2. Implement `AppController` in Rust with full 1:1 state logic:
   - Pre-connect `validateAndBindForConnection()` (account active, plan active & unexpired, quota + traffic pack check, `POST /v1/client/devices` idempotent bind + local deduplication).
   - Remembered `preferredSystemProxyEnabled` / `preferredTunModeEnabled` across Disconnect/Connect.
   - `unbindDevice` (stops kernel/proxy immediately if unbinding active current device, keeps user signed in, treats `404 DEVICE_NOT_FOUND` as idempotent success).
   - 30-second active-connection guard heartbeat + 15-second-throttled window-focus sync + manual Refresh `evaluateActiveConnectionPolicyNow()`.
   - Strict `devices(for: membershipId)` filtering (`device.membershipId == membershipId`) + `plan.boundDeviceCount == 0` check + uncancellable `disconnectDueToPolicy`.
   - Hourly silent subscription auto-sync with hot-reload.
3. Implement `tray.rs` (System Tray icon, live integer speed tooltip, full dynamic bilingual menu with plan name, System Proxy/TUN toggles, routing mode, favorite nodes, quick node switcher with flags).
4. Implement `exit_cleanup.rs`: on `Ctrl+Q` / Tray Quit / `SIGTERM` / `SIGINT` / `CTRL_CLOSE_EVENT`, **synchronously** restore System Proxy and TUN DNS, send `stopMihomo` to Helper, and terminate user-mode Mihomo.

### Phase 3 — Vantage Frontend (`src/`)
1. Sync `vantage-tokens.css` from `/Users/danielssun/Projects/aurelix/apps/web/src/styles/portal/tokens.css` and implement `Dark` / `System` / `Light` theme switching.
2. Implement `src/i18n/` (`zh-Hans` / `en` + `system` auto-detect, locale-aware date formatting, complete `notice(appNotice)` resolver for all 28 `AppNotice` variants).
3. Implement isolated Zustand stores (`appStore`, `accountStore`, `proxyStore`, `trafficStore`, `connectionStore`, `logStore`) so 1Hz traffic ticks never re-render the full window, and `WS /connections` only runs while ConnectionsView is mounted.
4. Build all 6 views with 1:1 visual & interaction parity per `docs/ui/layout-and-features.md`:
   - `LoginView` (animated Auth Horizon canvas backdrop, Email/Password, Google/GitHub OAuth, Create Account link, HWID footer, quick language toggle)
   - `MainLayout` (214px sidebar with Aurelix mark + `Aurelix` title, 5 nav items, isolated live status/speed footer, clipped detail pane)
   - `OverviewView` (Hero connect card with active node + flag, independent System Proxy & TUN toggles + first-connect TUN onboarding modal, Terminal proxy copy; Account card with Refresh linked to policy check; Plan & Traffic card with Active Plans / Traffic Packs tabs, Purchase links, overage callout, Re-sync loading/done feedback, collapsible per-plan device list & unbind confirmation)
   - `ProxiesView` (Clash-Verge-style collapsible group cards, sort Original/Latency/Name, inline group search, group & single-node direct ping with progress & color coding, country flags, favorite star pin)
   - `ConnectionsView` (live throughput header, search, Close All, virtualized rows with single close)
   - `LogsView` (compact level filter pills, search, Pause/Resume, Clear, 24h `HH:mm:ss` monospace stream)
   - `SettingsView` (General: Language, Appearance, Launch at Login, Local Proxy Port + Apply, Allow LAN, Log Level; Enhanced Mode TUN + Service Install/Uninstall; Account & Devices: HWID + Copy, Sign Out; About & Updates: Auto-check, Version, Check for Updates, Open Data Folder)

### Phase 4 — Verification Gate (Must All Pass Before Finishing)
1. `./scripts/sync-contracts.sh --check` exits 0 (zero drift).
2. `cargo test --workspace` passes all unit tests (config builder, YAML parser, latency prober, system proxy snapshot/recovery, auth PKCE/refresh rotation, region flags, helper UDS/pipe IPC).
3. `npm run typecheck && npm run build` succeeds with zero TypeScript or Vite errors.
4. `cargo check --workspace` succeeds cleanly.
5. Verify zero hardcoded user-facing Chinese/English copy exists inside `crates/` or `src-tauri/`.
```
