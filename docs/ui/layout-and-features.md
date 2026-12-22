# Aurelix Desktop 1:1 UI Layout, Vantage Theme & Feature Specification

This document is the pixel-level, interaction-level 1:1 specification of **Aurelix for macOS** (`/Users/danielssun/Projects/aurelix-apple`) adapted cleanly for **Aurelix Desktop (Windows & Linux)** in Tauri v2 + React + TypeScript.

---

## 1. Visual Design System — Vantage (Direct Web Token Reuse)

- **Canonical CSS Tokens**: Directly reuse `/Users/danielssun/Projects/aurelix/apps/web/src/styles/portal/tokens.css` (copy/import into `src/styles/vantage-tokens.css`).
- **Appearance Modes**: `Dark` (default) / `System` / `Light`, applied cleanly via `data-theme="dark" | "light"` on `<html>` + synced with Tauri native window theme (`setTheme`).
- **Visual Style**: Use restrained, high-contrast surfaces with chromatic-lime accents and flat panels. Avoid glossy gradients and heavy drop shadows.
- **Core Dark Tokens**:
  - Canvas / Main Detail Backdrop: `#000000` (`--paper`) / `#050506` (`--ac-canvas`)
  - Sidebar Backdrop: `#000000` (`--paper`)
  - Panel Surface: `#0A0A0A` (`--paper-2`), Elevated Surface: `#141518` / `#161616` (`--paper-3`)
  - Hairline Borders: `1px solid #262626` (`--rule`), Strong Border: `#32353E` / `#3A3A3A`
  - Text Ink: Primary `#EDEDED`, Secondary `#BDBDBD`, Muted `#9B9B9B`
  - Brand Accent: Chromatic Lime `#C2EF74` (hover `#D1F59A`), On-Accent Text: `#1C3012`
  - Semantic Status:
    - Success / Connected / `<150ms`: `#2BD99C` on `#001C12`
    - Warning / Busy / `150–350ms`: `#EFC35B` on `#2B2005`
    - Danger / Error / Disconnect / `>350ms`: `#FF858D` on `#2D0C10`
    - Info / Download Speed: `#64B5FF` on `#001B33`
- **Light Mode Parity**: Crisp `#FAFAFA` / `#FFFFFF` surfaces, `#E5E7EB` hairlines, `#111827` primary ink, `#4B5563` secondary ink, darkened accessible lime accent text (`#3F6212`) on light surfaces while keeping `#C2EF74` pill fills with `#1C3012` text.
- **Shared Component Primitives**:
  - **Vantage Panel**: Default `border-radius: 12px` within the `10–14px` panel range, `1px solid var(--rule)`, padding `16–18px`, and a flat surface.
  - **Primary CTA Button**: Pill (`border-radius: 9999px`), height `34–36px`, `#C2EF74` fill + `#1C3012` semibold text.
  - **Secondary Button**: Pill, `#161616` surface + `1px solid #3A3A3A` + `#EDEDED` text (compact variant height `28–30px`).
  - **Danger Button**: Pill, `#2D0C10` fill + `1px solid rgba(255,133,141,0.35)` + `#FF858D` text.
  - **Vantage Segmented Control**: Pill container with `#C2EF74` active thumb + `#1C3012` text (or neutral equal-width segmented control in Settings for Language/Appearance).
  - **Vantage Status Pill**: Small capsule with optional leading 6px status dot + uppercase/medium text.
  - **Vantage Banner Notice**: Full-width rounded `10px` bar with leading icon, localized message, and trailing `×` dismiss button. **Every error/status banner auto-dismisses after 5 seconds.**
  - **Tabular Numerals**: Every speed, byte count, latency, port, date, and timestamp uses `font-variant-numeric: tabular-nums` / monospace.

---

## 2. Window & Global Navigation Shell (`MainLayout.tsx`)

- **Default Window Size**: `1040 × 700` (min `880 × 580`), single-instance window.
- **Two-Column Split Layout**:
  - **Left Sidebar (`width: 214px`, fixed)**:
    - **Top Brand Header (`height: 52px`)**:
      - `26×26px` rounded-`7px` obsidian badge (`#141415`, `0.75px` subtle white border) containing the geometric **Aurelix `A` Mark** (`#C2EF74`).
      - Text: `Aurelix` (`16px`, medium weight). **No platform subtitle like "WINDOWS" or "LINUX".**
    - `1px` horizontal hairline divider.
    - **5 Navigation Items** (`padding: 12px 10px`, vertical gap `4px`):
      1. `Overview` / `概览` (Gauge icon)
      2. `Proxies` / `节点` (Network nodes icon)
      3. `Connections` / `连接` (Bidirectional arrows icon)
      4. `Logs` / `日志` (Document icon)
      5. `Settings` / `设置` (Gear icon)
      - Selected item: elevated surface fill + `1px` border + lime icon + trailing `5px` lime dot.
    - Flexible spacer.
    - `1px` horizontal hairline divider.
    - **Sidebar Status Footer (`padding: 14px`)**:
      - Row 1: Leading status dot + live status label (`TUN Protected` / `Proxy Active` / `Ready` / `Disconnected`) + optional `TUN` capsule badge when TUN is active.
      - Row 2 (when running): Isolated 1Hz `↓ X KB/s` (blue `#64B5FF`) & `↑ Y KB/s` (lime `#C2EF74`) telemetry in `tabular-nums`.
      - **Never** couple latency probing state to this footer.
  - **Right Detail Pane (`flex: 1`, `overflow: hidden`)**:
    - Each view owns its own top header bar (`height: 52px`, matching sidebar header height with aligned `1px` bottom border) and scrollable content area (`overflow-y: auto`) so scrolled content never bleeds into the top bar.

---

## 3. Page-by-Page 1:1 Specification

### 3.1 Login Page (`LoginView.tsx`)
Shown full-window whenever `!accountStore.isAuthenticated`:
- **Animated Auth Horizon Backdrop**:
  - Full-bleed HTML5 `<canvas>` (`requestAnimationFrame`, aligned with Aurelix Web Portal auth horizon): subtle obsidian radial horizon glow with slow-breathing chromatic-lime atmospheric arc and faint horizon grid lines.
- **Top-Right Quick Language Toggle**: Compact pill button (`English` / `中文`).
- **Centered Auth Card (`max-width: 400px`)**:
  - Aurelix Logo Mark (`44×44px`) + `Welcome back` / `欢迎回来` + `Sign in to your Aurelix account` / `登录您的 Aurelix 账号`.
  - Optional `Update Required` warning banner (when `426`).
  - Optional `VantageBannerNotice` error banner (auto-dismisses after 5s, manual `×`).
  - **Email Input** + **Password Input** (supports `Enter` key submit).
  - **Primary Pill CTA**: `Sign In` / `登录` (shows spinner + `Signing In…` / `正在登录…` while busy).
  - Horizontal `OR` / `或` divider.
  - **OAuth Buttons** (equal-width row or stacked secondary pills):
    - `Continue with Google` / `使用 Google 登录`
    - `Continue with GitHub` / `使用 GitHub 登录`
  - **Registration Link Row**:
    - `Don't have an account?` / `还没有账号？` + clickable link `Create account` / `立即注册` → opens `AURELIX_REGISTER_URL` (`https://portal.aurelixes.com/register`) in system browser.
  - **Footer**: Muted monospaced `Device: <first 12 chars of HWID>` (non-intrusive).

### 3.2 Overview Page (`OverviewView.tsx`)
Top bar: Page title (`Overview` / `概览`). Scrollable stack (`max-width: 920px`, gap `16px`, padding `18px`):
1. **Top Banners** (only shown when active):
   - `Update Required` warning banner (if `426`).
   - Unified Error Banner (`appStore.lastErrorNotice ?? accountStore.lastErrorNotice`), resolved via `i18n.notice(notice)`, auto-dismisses after 5s + `×`.
   - `Recovered system proxy settings…` info banner (if `recoveredStaleProxyOnLaunch`, auto-dismisses after 5s + `×`).
2. **Hero Connection Card**:
   - **Row 1**:
     - Left: Circular `44×44px` shield icon badge (green glow when protected, muted when idle) + Title (`TUN Protected` / `Proxy Active` / `Not Connected`) + Status Pill (`ONLINE` / `IDLE` / `Connecting…` / `Disconnecting…`) + **Active Node Subtitle** showing the currently selected proxy node with its country/region flag (e.g., `🇯🇵 东京-JP-01-HY2-倍率:1`, or `Direct Mode` when in Direct mode, or `No node selected` when empty — **never** show `127.0.0.1:7890`).
     - Right: Primary Pill CTA (`Connect` / `立即连接`) or Danger Pill CTA (`Disconnect` / `断开连接`) with loading spinner while transitioning.
       - First-connect TUN onboarding modal: If Helper is not installed and user hasn't been prompted yet, show dialog offering **"Install & Connect"** vs **"Use System Proxy"**.
   - `1px` divider.
   - **Row 2**:
     - Left: Routing Mode Segmented Control (`Rule` / `Global` / `Direct` | `规则` / `全局` / `直连`).
     - Right: Live 1Hz Throughput Badge (`↓ 0 B/s   ↑ 0 B/s`).
   - `1px` divider.
   - **Row 3**:
     - Left: Two independent toggle chips:
       - `System Proxy` / `系统代理` toggle switch
       - `TUN Mode` / `TUN 模式` toggle switch (if Helper not installed when toggled ON, triggers one-click UAC / `pkexec` installation first!)
     - Right: `Terminal Proxy` / `终端代理命令` button → copies OS-appropriate export snippet to clipboard and shows `Copied Command` / `已复制命令` for 2s:
       - Linux: `export http_proxy=http://127.0.0.1:<port> https_proxy=http://127.0.0.1:<port> all_proxy=socks5://127.0.0.1:<port>`
       - Windows (PowerShell): `$env:HTTP_PROXY="http://127.0.0.1:<port>"; $env:HTTPS_PROXY="http://127.0.0.1:<port>"; $env:ALL_PROXY="socks5://127.0.0.1:<port>"`
3. **Standalone Account Card**:
   - Header: `ACCOUNT` / `账号信息` + compact `Refresh` / `刷新` button (with spinner; after refreshing, immediately runs `evaluateActiveConnectionPolicyNow()` if connected).
   - User email + status pill (`ACTIVE` / `正常`) + monospaced `User ID: <id>`.
   - 3-column metadata strip:
     - `Bound Devices` / `已绑定设备` counts unique devices by `hwid` across the memberships shown in the plan tab, using only matching membership IDs.
     - `Current Device` / `当前设备`: machine hostname
     - `Credential` / `订阅凭证`: `Active` / `已就绪` (or `Not Issued` / `未签发`)
4. **Plan & Traffic Card**:
   - Header row:
     - Left: Segmented Tabs: `Active Plans (N)` / `生效套餐 (N)` and `Traffic Packs (M)` / `已购流量包 (M)`.
     - Right: Secondary CTA pill `Purchase Plan` / `购买套餐` (or `Buy Traffic Pack` / `购买流量包` on packs tab) → opens `AURELIX_PRICING_URL` (`https://portal.aurelixes.com/pricing`).
   - **Active Plans Tab** includes connectable plans and unexpired plans with `status = quota-exhausted`. Expired, cancelled, closed, and user-disabled plans are excluded.
     - The tab count and empty state use the memberships shown in the list.
     - Unexpired quota-exhausted cards show a danger badge and a full danger progress bar. Their primary action opens the pricing page to buy a traffic pack.
     - For each connectable plan card:
       - Title row: Plan Name + `ACTIVE` / `生效中` badge + `SYNCED` / `已同步` badge (if currently active profile) + Right button: `Re-sync` / `重新同步` (or `Sync & Apply` / `同步并应用`) with spinning `Syncing…` → checkmark `Synced` feedback for 1.8s.
       - Metadata row: Shared/Dedicated · Subscription/One-time · Start date · Expiry date (locale-formatted).
       - Traffic Progress Bar: Left-to-right fill (`used / total`), `Used X GB / Y GB` on left, `↑ A GB  ↓ B GB` on right.
       - Overage callout (when `used > total`): explicitly shows `Over base plan +X GB (using traffic pack)` if traffic pack balance > 0, or `Over base plan +X GB`.
       - `1px` divider.
       - **Collapsible Per-Plan Device Section**:
         - Header: Device icon + `Devices X/Y` (when `deviceLimit > 0`) or `Devices X · Unlimited` (when `deviceLimit == null || 0`) + expand/collapse chevron.
         - Expanded list (strictly scoped to `device.membershipId == plan.membershipId`):
           - Empty hint: `No devices bound to this plan yet. Connecting will bind this machine automatically.`
           - Each device row: Device Name + `THIS DEVICE` / `本机` green pill (if `isCurrent`) + `Last active: <locale datetime>` + Right Danger button (`Unbind This Device` / `解绑当前设备` with confirm modal, or `Unbind` / `解绑` for other devices).
   - **Traffic Packs Tab**:
     - Summary header: `Total Remaining X GB`.
     - Empty state if 0 purchased packs.
     - Each pack card: `<Capacity> Traffic Pack` + `AVAILABLE` / `DEPLETED` badge + Purchased date + Remaining / Used progress bar (`usageFraction`, left-to-right).

### 3.3 Proxies Page (`ProxiesView.tsx`)
Clash-Verge-inspired collapsible accordion layout styled in Vantage:
- **Top Header Bar (`height: 52px`)**:
  - Left: Routing Mode Segmented Control (`Rule` / `Global` / `Direct`).
  - Right: `Refresh` / `刷新` button (refreshes from Mihomo when running, or syncs active plan & re-parses offline YAML when stopped).
- **Empty State**: If no nodes synced yet, show centered icon + `No Nodes Available` + hint to sync plan from Overview.
- **Collapsible Proxy Group Cards**:
  - First group expanded by default.
  - **Group Header Row**:
    - Left: Group Name (`15px` semibold) + Protocol/Type pill (`Selector` / `URLTest` / `Fallback`) + currently selected node name (with country flag) + node count (`N`).
    - Right toolbar (compact icon buttons):
      1. Sort cycle button (`Original` → `Latency` → `Name`)
      2. Search toggle button (reveals inline filter input for that group)
      3. Group Ping / Delay Test button (triggers direct physical-NIC latency test for all nodes in group; shows progress indicator while testing)
      4. Expand/Collapse chevron
  - **2-Column Responsive Node Grid** (`grid-template-columns: repeat(auto-fill, minmax(280px, 1fr))` or 2-column grid, gap `10px`, padding `14px`):
    - Each **Node Card**:
      - Selected state: subtle chromatic-lime border (`#C2EF74/60`) + lime-tinted surface (`rgba(194,239,116,0.08)`).
      - Top row: Country/Region emoji flag (auto-detected from node name, e.g. `🇯🇵`, `🇭🇰`, `🇸🇬`, `🇺🇸`, `🇦🇺`, `🇹🇼`, `🇬🇧`, `🇩🇪`, `🇰🇷`, etc.) + Node Name (single-line truncated with tooltip) + Favorite Star pin button (pins/unpins to System Tray favorites).
      - Bottom row:
        - Left: Protocol badge (`Vless`, `Hysteria2`, `Trojan`, `VMess`, `Shadowsocks`, `URLTest`, etc.) + if group node (e.g. `Auto`), shows its resolved active child node.
        - Right: Clickable Latency label (clicking tests single node directly):
          - Testing: subtle inline progress spinner / shimmer
          - `< 150ms`: `#2BD99C` (`XX ms`)
          - `150–350ms`: `#EFC35B` (`XXX ms`)
          - `> 350ms`: `#FF858D` (`XXX ms`)
          - Timeout: `#FF858D` (`Timeout` / `超时`)
          - Untested: muted `Ping` / `测速`
    - Clicking a node card selects it immediately (patches Mihomo if running; persists offline selection & applies automatically on connect).

### 3.4 Connections Page (`ConnectionsView.tsx`)
Starts `WS /connections` on mount and stops it on unmount:
- **Top Header Bar (`height: 52px`)**:
  - Left: Compact stat pills (`Active N`, `Total ↓ X`, `Total ↑ Y`) + live `DOWNLOAD` / `UPLOAD` rates.
  - Right: Search input (`Search host, IP, process, or rule…`) + Danger compact button `Close All` / `全部断开`.
- **Traffic Chart**: The curves and live rates share matching download and upload colors in each theme. Hovering snaps to the nearest sample and shows a crosshair, both rates, and the sample time (`HH:mm:ss`) in a single line above the chart.
- **Connection List** (virtualized for smooth 1Hz updates):
  - Empty states: `Not Connected`, `No Active Connections`, or `No Matching Connections`.
  - Each row: Host/IP + port, Process name, Matched Rule pill, Proxy Chain pill, Up/Down bytes & speed (`tabular-nums`), and single-row `×` close button.

### 3.5 Logs Page (`LogsView.tsx`)
- **Top Header Bar (`height: 52px`)**:
  - Left: Compact Level Filter Pills (`All`, `Error`, `Warning`, `Info`, `Debug`, `Kernel`).
  - Right: Search input (`Search logs…`) + compact icon buttons for `Pause`/`Resume` and `Clear`.
- **Log Stream** (ring buffer max 1000 lines, auto-scroll unless paused):
  - Monospace rows: 24-hour `HH:mm:ss` timestamp + color-coded level pill (`ERROR` red, `WARNING` amber, `INFO` blue, `DEBUG` muted, `KERNEL` lime accent) + message text.

### 3.6 Settings Page (`SettingsView.tsx`)
Scrollable vertical stack (`max-width: 820px`, gap `16px`, padding `18px`), with top `VantageBannerNotice` if `appStore.lastErrorNotice != null`:
1. **GENERAL / 常规**:
   - **Language / 语言**: Neutral equal-width 3-segment control (`System` / `简体中文` / `English`).
   - **Appearance / 外观**: Neutral equal-width 3-segment control (`Dark` / `System` / `Light`).
   - **Launch at Login / 开机自动启动**: Toggle switch (`tauri-plugin-autostart`).
   - **Local Proxy Port / 本地代理端口**: Numeric input (`1024–65535`) + `Apply` / `应用` button.
   - **Allow LAN Sharing / 允许局域网共享**: Toggle switch.
   - **Log Level / 日志级别**: Clean single-chevron select (`debug`, `info`, `warning`, `error`, `silent`).
2. **ENHANCED MODE (TUN) / 增强模式 (TUN)**:
   - **Enable Enhanced Mode / 开启增强模式**: Toggle switch + concise subtitle (`Routes all system traffic, including apps that ignore system proxy.`).
   - **System Network Service / 系统网络服务**: Status pill (`Active` / `Not Installed` / `Unavailable`) + `Install Service` / `Uninstall` button (triggers native UAC on Windows or `pkexec` on Linux).
3. **ACCOUNT & DEVICES / 账号与设备** (note: bound device list is managed per-plan on Overview, **NOT** duplicated here):
   - **Device ID / 设备标识**: Monospaced 64-char HWID + `Copy` / `复制` button + subtitle (`<Hostname> · <Arch> · <OS Version>`).
   - `1px` divider.
   - **Current Account / 当前账号**: Email + Danger `Sign Out` / `退出登录` button (disconnects proxy/TUN & stops kernel before clearing keyring).
4. **ABOUT & UPDATES / 关于与更新**:
   - **Automatically Check for Updates / 自动检查更新**: Toggle switch.
   - Version (`Aurelix vX.Y.Z`) and a `Check for Updates` / `检查更新` button.

---

## 4. Centralized `AppNotice` & i18n Contract

All user-facing notices are emitted by Rust as a tagged `AppNotice` enum and translated exclusively in `src/i18n/catalog.ts` (`zh-Hans` & `en`). Required `AppNotice` variants (1:1 with `aurelix-apple`):
- `accountDisabled`
- `noActivePlan`
- `planQuotaExhausted { planName }`
- `deviceLimitExceeded { planName?, limit? }`
- `planInactive`
- `autoDisconnectedAccountDisabled`
- `autoDisconnectedPlanExpired`
- `autoDisconnectedQuotaExhausted { planName }`
- `autoDisconnectedDeviceUnbound { planName }`
- `tunHelperRequired`
- `invalidPortRange`
- `launchAtLoginFailed { detail }`
- `helperInstallFailed { detail }`
- `helperDaemonDidNotStart`
- `signInRequiredToSync`
- `noActiveMembershipToSync`
- `invalidCredentials`
- `sessionExpired`
- `oauthSecurityFailed`
- `tokenReuseDetected`
- `networkError { detail }`
- `invalidURL { url }`
- `invalidConfigYAML`
- `kernelUnavailable`
- `kernelNotReady`
- `systemProxyFailed { detail }`
- `serverError { statusCode, message }`
- `raw { message }`

**Copy Hygiene Rule**: Never mention internal engine/framework names (`Mihomo`, `Tauri`, `Rust`, `Sparkle`, `Privileged Helper`, `UDS`, `Named Pipe`, `Zod`, `Contract`) in user-facing UI text.
