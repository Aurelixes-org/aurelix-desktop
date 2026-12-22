# Aurelix Desktop Architecture Overview (Windows & Linux)

**Reference Implementation**: `/Users/danielssun/Projects/aurelix-apple` (macOS Swift/SwiftUI)
**Target Stack**: **Tauri v2** (Rust backend workspace + React 19 + TypeScript + Vite frontend)
**Target Platforms**: Windows 10/11 (`x86_64`, `aarch64`) & Linux (`x86_64`, `aarch64`, X11/Wayland)

---

## 1. Workspace & Module Layout

```text
aurelix-desktop/
├── AGENTS.md                           # Engineering rules, Vantage tokens, SSOT rules
├── scripts/
│   ├── sync-contracts.sh               # Syncs @aurelix/contracts SSOT -> contracts/
│   ├── sync-contracts.mjs
│   └── fetch-mihomo.sh                 # Downloads official Mihomo v1.19.35 sidecars
├── contracts/                          # Generated JSON Schema SSOT (DO NOT EDIT)
│   ├── manifest.json
│   ├── client-schemas.json
│   ├── schemas.json
│   └── README.md
├── docs/                               # Complete 1:1 specifications & AI prompt
├── src/                                # React + TypeScript UI (Tauri frontend)
│   ├── styles/
│   │   ├── vantage-tokens.css          # Directly synced/imported from aurelix web tokens.css
│   │   └── app.css                     # Vantage desktop components & layout primitives
│   ├── i18n/
│   │   ├── index.ts                    # I18nStore (system / zh-Hans / en) + date formatters
│   │   ├── catalog.ts                  # All UI labels & AppNotice translations (zh-Hans / en)
│   │   └── regionFlag.ts               # Country/region emoji flag detector (1:1 with ProxyRegionFlag)
│   ├── contracts/
│   │   └── schemas.ts                  # Re-exports / validates against @aurelix/contracts Zod schemas
│   ├── stores/                         # Isolated Zustand stores (high-frequency isolation!)
│   │   ├── appStore.ts                 # Lifecycle, mode, systemProxy, tunMode, helperState, notices
│   │   ├── accountStore.ts             # Auth, accountSummary, trafficAccount, devices, plans
│   │   ├── proxyStore.ts               # Groups, nodes, selections, latency results, favorites
│   │   ├── trafficStore.ts             # Isolated 1Hz WS /traffic store
│   │   ├── connectionStore.ts          # Isolated WS /connections store (active only on Connections page)
│   │   └── logStore.ts                 # Isolated WS /logs ring buffer (max 1000 entries)
│   ├── components/                     # Shared Vantage primitives (Panel, Pill, Segmented, Banner, ToggleChip)
│   └── views/
│       ├── LoginView.tsx               # Auth Horizon animated backdrop + Email/OAuth login
│       ├── MainLayout.tsx              # 214px Sidebar + clipped detail pane
│       ├── OverviewView.tsx            # Hero connect card + Account card + Plan/Traffic/Device card
│       ├── ProxiesView.tsx             # Clash-Verge-style collapsible group cards + 2-col node grid
│       ├── ConnectionsView.tsx         # Live throughput + searchable connection table
│       ├── LogsView.tsx                # Compact level filters + 24h monospace log stream
│       └── SettingsView.tsx            # General + TUN Helper + Account/HWID + Updates
├── src-tauri/                          # Tauri v2 host binary
│   ├── Cargo.toml
│   ├── tauri.conf.json                 # Single-instance, deep-link `aurelix://`, updater, sidecars
│   ├── binaries/                       # Official Mihomo v1.19.35 per target triple
│   └── src/
│       ├── main.rs / lib.rs            # Tauri builder, tray, commands, lifecycle hooks
│       ├── commands/                   # Tauri IPC commands (thin wrappers over crates)
│       ├── tray.rs                     # System tray icon + dynamic menu + live speed tooltip
│       └── exit_cleanup.rs             # Synchronous cleanup on Exit / SIGTERM / Ctrl+C
└── crates/                             # Modular Rust workspace (1:1 with Packages/AurelixCore)
    ├── aurelix-shared/                 # AppPaths, CoreModels, AppNotice enum, ProxyRegionFlag
    ├── mihomo-core/                    # MihomoProcessManager, ConfigBuilder, IPC Client, YAML parser, DirectNodeLatencyProber
    ├── system-proxy-core/              # Atomic proxy_snapshot.json + Windows Registry / Linux DE adapters
    ├── aurelix-service/                # Control HTTP client, PKCE OAuth, OS Keyring, HWID, ProfileManager
    ├── helper-client/                  # IPC client (Windows Named Pipe / Linux UDS) + HelperServiceManager
    └── helper-service/                 # Standalone privileged daemon binary (`aurelix-helper`) for TUN
```

---

## 2. Mihomo Control Plane (`crates/mihomo-core`)

- **Kernel**: Official unmodified **Mihomo `v1.19.35`**. Never fork or patch Mihomo.
- Bundle it as `aurelix-core-<target-triple>[.exe]` alongside `aurelix-helper-<target-triple>[.exe]`. The app identifier is `link.aurelixes.desktop`, and the privileged helper identifiers are `aurelix-helper` and `link.aurelixes.desktop.helper`.
- **Transport (Zero Local TCP Port Conflicts)**:
  - **Linux**: `external-controller-unix` over Unix Domain Socket:
    - User mode: `/run/user/<uid>/aurelix/aurelix-core.sock`
    - Privileged TUN mode: `/run/aurelix-private/aurelix-core.sock`
    - Always enforce path length `< 100` bytes (`sun_path` limit is 108 bytes on Linux).
    - Require owner-only (0700) parent directories, owned by the session user or root respectively. The Helper mediates privileged controller access. Reject unsafe paths, including symlinks.
  - **Windows**: `external-controller-pipe` over Named Pipe:
    - User mode: `\\.\pipe\aurelix-core-<sid>`
    - Privileged TUN mode: `\\.\pipe\aurelix-core-service`

- **Crash recovery** uses `aurelix-watchdog`, armed before changes to system proxy or TUN DNS. A pipe carries the normal disarm signal. On unexpected exit the watchdog restores the user proxy snapshot and recovers the user core from its verified `aurelix-core.pid.json` record. The Helper owns the privileged DNS snapshot and independently monitors the authenticated client process. On Windows, a job that forbids process breakaway prevents arming, so the app leaves the network settings untouched. Recovery events are recorded in `watchdog.log` in the app data directory.
- **Runtime Config Injection (`MihomoConfigBuilder`)**:
  - Reject empty or HTML responses before writing any profile.
  - Inject runtime header: `mixed-port`, `allow-lan`, `mode`, `log-level`, `external-controller-unix` (Linux) or `external-controller-pipe` (Windows).
  - When `tunEnabled == true`, inject:
    - `tun:` block (`enable: true`, `stack: system`, `auto-route: true`, `auto-detect-interface: true`, `dns-hijack: ["any:53", "tcp://any:53"]`, `strict-route: true`)
    - `dns:` block (`enable: true`, `enhanced-mode: fake-ip`, `fake-ip-range: 198.18.0.1/16`, reliable bootstrap/nameservers) if not already enabled in the subscription YAML.
- **Hot-Reload Race Handling**:
  - During `PUT /configs?force=true`, Mihomo unlinks and re-binds its controller socket/pipe.
  - Poll `GET /version` every 120ms for up to 4.0s (`waitForKernelReady`) before re-attaching `WS /traffic`, `WS /logs`, applying saved proxy selections, and refreshing proxies.
  - Never leave `lifecycleState` stuck in `reloading`.
- **Offline YAML Parsing (`MihomoYAMLProxyParser`)**:
  - When disconnected, parse `proxies:` and `proxy-groups:` directly from the active synced profile YAML so the Proxies page always displays the user's plan nodes and supports offline selection + direct latency probing.

---

## 3. System Proxy Safety (`crates/system-proxy-core`)

**Golden Rule: Never leave the user offline.**

1. **Atomic Snapshot Before Mutation**:
   - Before enabling system proxy, read the current OS proxy state and atomically write `proxy_snapshot.json` (write to `.tmp` + `rename`) in the app data directory.
2. **Platform Adapters**:
   - **Windows**:
     - Read/write `HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings` (`ProxyEnable`, `ProxyServer`, `ProxyOverride`, `AutoConfigURL`).
     - Notify WinINet immediately via `InternetSetOptionW(NULL, INTERNET_OPTION_SETTINGS_CHANGED, ...)` and `InternetSetOptionW(NULL, INTERNET_OPTION_REFRESH, ...)`.
   - **Linux**:
     - Detect desktop environment (`XDG_CURRENT_DESKTOP`):
       - GNOME / Cinnamon / Budgie: `gsettings set org.gnome.system.proxy ...` (`mode`, `http`, `https`, `socks`, `ignore-hosts`).
       - KDE Plasma: `kwriteconfig5` / `kwriteconfig6` on `kioslaverc` + D-Bus reload notification.
       - Fallback: document/expose terminal proxy export command.
3. **Default Bypass List**:
   - Always include: `127.0.0.1`, `localhost`, `::1`, `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `*.local`, `aurelixes.link`, `portal.aurelixes.com` (and `<local>` on Windows).
4. **Stale Snapshot Recovery on Launch**:
   - On startup, if `proxy_snapshot.json` exists from a previous crash / `SIGKILL`, check whether the current OS proxy still points to Aurelix's `127.0.0.1:<port>`.
   - If YES → restore the snapshot, delete `proxy_snapshot.json`, emit `recoveredStaleProxyOnLaunch = true` (5s auto-dismiss info banner).
   - If NO (the user manually changed proxy settings while Aurelix was dead) → do NOT clobber their settings; simply remove the stale snapshot.
5. **Disable and Exit**: Restore the System Proxy snapshot on disable and on actual application exit, including `SIGTERM`, `SIGINT`, and Windows `CTRL_CLOSE_EVENT`. Apply exit cleanup when a close or exit request terminates the app. Hiding the window to the tray keeps the session running.

---

## 4. Privileged TUN Helper (`crates/helper-service` & `crates/helper-client`)

- **App must remain 100% usable in System Proxy mode without the Helper installed.**
- **Wire Protocol**: Newline-delimited JSON over Named Pipe (Windows) / UDS `/run/aurelix-helper.sock` (Linux):
  - Requests: `ping`, `status`, `startMihomo { binaryPath, configPath, workingDirectory, mihomoSocketPath }`, `stopMihomo`.
  - Responses: `{ ok: bool, running: bool, pid?: u32, errorMessage?: string }`.
- **One-Click Installation & Removal**:
  - **Windows**: Trigger native UAC prompt (`ShellExecuteW("runas")`) to install and start the `AurelixHelper` Windows Service running as `LocalSystem`, with a restrictive Named Pipe DACL permitting only local authenticated user / signed Aurelix client.
  - **Linux**: Trigger native PolicyKit prompt (`pkexec`) to install `/usr/local/bin/aurelix-helper` and `/etc/systemd/system/aurelix-helper.service`, then `systemctl daemon-reload && systemctl enable --now aurelix-helper.service`. Verify peer credentials (`SO_PEERCRED`) on every UDS connection.
- **First-Connect Onboarding**:
  - On first click of **Connect** when Helper is not installed, show a modal dialog offering **"Install & Connect"** vs **"Use System Proxy"** (remembered via local preference so it only prompts once).
- **TUN DNS Takeover & Safe Restoration (`tun_dns_snapshot.json`)**:
  - **Why**: With `auto-route: true`, OS DNS queries sent to a LAN router (`192.168.x.x` / `fe80::...`) still leave via the physical NIC and bypass Mihomo's `dns-hijack: any:53`, causing terminal `curl`/CLI tools to receive poisoned IPs (`SSL_ERROR_SYSCALL` / TLS timeout).
  - **How**: When enabling TUN, atomically persist `tun_dns_snapshot.json` before setting active OS DNS to `198.18.0.2` (which routes directly into the TUN interface so every DNS query is hijacked into Mihomo Fake-IP):
    - **Windows**: Set DNS on the active interface / Wintun adapter (`netsh` / `SetInterfaceDnsSettings`) and flush DNS cache (`DnsFlushResolverCache`).
    - **Linux**: Configure DNS via `resolvectl dns <tun-if> 198.18.0.2` + `resolvectl domain <tun-if> '~.'` (or atomic `/etc/resolv.conf` backup/restore when `systemd-resolved` is not active).
  - **Restoration**: Always restore original DNS **before** stopping Helper Mihomo on TUN disable, on normal quit, and via stale-snapshot recovery on launch (only if current DNS still equals `198.18.0.2`, never clobbering manual user edits).
  - Note: `DirectNodeLatencyProber` binds directly to the physical NIC and queries physical UDP DNS (`223.5.5.5` / `119.29.29.29`), so TUN DNS takeover never affects node latency tests.
- **Synchronous Exit Cleanup (`exit_cleanup.rs`)**:
  - On normal quit (`Ctrl+Q`, Tray → Quit, `SIGTERM`, `SIGINT`, Windows `CTRL_CLOSE_EVENT`):
    1. Synchronously restore System Proxy from `proxy_snapshot.json`.
    2. Synchronously restore TUN DNS from `tun_dns_snapshot.json`.
    3. Synchronously send `stopMihomo` to the Helper (1s socket/pipe timeout) so root TUN never leaks as an orphan process.
    4. Synchronously terminate any user-mode Mihomo child process.

---

## 5. Direct Physical-NIC Node Latency Prober (`crates/mihomo-core/src/latency.rs`)

- **Goal**: Measure true **local → proxy node** RTT (comparable to Shadowrocket / Clash Verge direct ping), completely unaffected by active System Proxy (`127.0.0.1:7890`) or active TUN (`wintun` / `utun`) or Fake-IP (`198.18.0.0/15`).
- **How**:
  1. Identify the active physical default-route interface (excluding `lo`, `utun*`, `tun*`, `tap*`, `wg*`, `wintun`, `vEthernet*`).
  2. Resolve node hostname directly via UDP DNS (`223.5.5.5:53` / `119.29.29.29:53` / physical interface DNS) on a socket bound to that physical NIC — never via OS `getaddrinfo` when TUN Fake-IP is active.
  3. Measure TCP handshake RTT (for TCP/VLESS/VMess/Trojan/SS/etc.) or UDP/TCP reachability (for Hysteria2/TUIC) on a raw socket bound directly to the physical NIC (`IP_UNICAST_IF` on Windows; `SO_BINDTODEVICE` on Linux), with 3000ms timeout and bounded concurrency (e.g. 8 concurrent probes).
  4. Never couple latency probing to the sidebar status indicator (`Ready` / `Disconnected`).

---

## 6. Single Instance, Tray & Window Lifecycle

- **Single Instance (`tauri-plugin-single-instance`)**:
  - Launching Aurelix again or opening an `aurelix://auth/callback?...` deep link focuses the existing main window instead of spawning duplicate windows.
- **System Tray**:
  - Always visible in the OS tray with status indicator (Connected / Disconnected) and tooltip showing live `↓ X KB/s  ↑ Y KB/s` (integer-rounded speeds, no decimal jitter).
  - Native context menu:
    - When unauthenticated: `Aurelix • Sign in required`, `Sign In…`, `Check for Updates…`, `Quit Aurelix`.
    - When authenticated: Active Plan label, `System Proxy (Active)` / `Enable System Proxy`, `Enhanced Mode (Active)` / `Enable Enhanced Mode` (or install hint), `Routing Mode` submenu (`Rule` / `Global` / `Direct`), `Sync Subscription`, `Favorite Nodes` submenu, `Quick Node (<primary group>)` submenu with country flags & checkmarks, `Open Aurelix`, `Disconnect Service` / `Start Service`, `Check for Updates…`, `Quit Aurelix`.
- **Remembered Connection Preferences**:
  - Clicking **Disconnect** (or auto-disconnecting on policy) turns off active System Proxy / TUN without overwriting `preferredSystemProxyEnabled` / `preferredTunModeEnabled`.
  - Clicking **Connect** restores the user's remembered System Proxy and/or TUN choices.
