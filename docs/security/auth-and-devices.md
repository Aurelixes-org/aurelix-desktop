# Authentication, Per-Plan Device Enforcement & Security Specification

## 1. Credential Storage & OAuth PKCE

- **OS Keyring (`keyring` crate)**:
  - Windows: Windows Credential Manager (`Aurelix Desktop` service).
  - Linux: Secret Service D-Bus (`libsecret` / GNOME Keyring / KWallet).
  - Store `{ accessToken, refreshToken, expiresAt }` as encrypted secret — never write tokens to plaintext JSON or `localStorage`.
- **OAuth 2.0 + PKCE (S256)**:
  1. Generate cryptographically random `state` (32 bytes base64url) and `codeVerifier` (32 bytes base64url); compute `codeChallenge = BASE64URL(SHA256(codeVerifier))`.
  2. Open system browser to:
     `{API_BASE_URL}/v1/client/auth/oauth/authorize?provider={google|github}&redirect_uri=aurelix://auth/callback&state={state}&code_challenge={codeChallenge}&code_challenge_method=S256`
  3. Capture deep link `aurelix://auth/callback?code=...&state=...` via `tauri-plugin-deep-link` + `tauri-plugin-single-instance`.
  4. Verify `state` matches exactly (otherwise emit `AppNotice::OAuthSecurityFailed`).
  5. Exchange the short-lived, single-use `code` with `codeVerifier` and `deviceMetadata` via `POST /v1/client/auth/oauth/exchange`.
- **Refresh Token Rotation**:
  - Refresh tokens are single-use. Serialize concurrent refresh attempts behind an async `Mutex` so two parallel requests never double-spend the same refresh token.
  - On `TOKEN_REUSE_DETECTED`, immediately stop proxy/TUN, purge keyring, sign out, and emit `AppNotice::TokenReuseDetected`.

---

## 2. Deterministic Hardware ID (HWID)

- **Formula**: `HEX(SHA-256(platformMachineId + "::" + appSalt))` (lowercase 64-char hex).
- **Platform Machine ID Sources**:
  - **Windows**: Registry `HKLM\SOFTWARE\Microsoft\Cryptography\MachineGuid`.
  - **Linux**: `/etc/machine-id` (fallback `/var/lib/dbus/machine-id`).
- **Device Metadata Sent to Control**:
  - `hwid`: 64-char SHA-256 hex
  - `name`: OS hostname / computer name
  - `platform`: `"windows"` or `"linux"`
  - `osVersion`: OS version string (e.g. `"Windows 11 23H2"`, `"Ubuntu 24.04"`)
  - `arch`: `"x86_64"` or `"aarch64"`
- **Threat Model**: HWID is a stable device identifier for per-plan slot binding, never a standalone authentication secret.

---

## 3. Per-Plan Device Limit & Binding Lifecycle

Device limits are enforced **per membership plan** (not globally at login), because one user may hold multiple active plans:
- `deviceLimit == null || deviceLimit == 0` → **Unlimited devices**.
- `deviceLimit > 0` → Maximum concurrent bound devices for that plan.

### 3.1 Pre-Connect Eligibility Check & Auto-Bind (`validateAndBindForConnection`)
Executed before enabling System Proxy or TUN (when authenticated):
1. Ensure `accountSummary` is loaded.
2. Check `summary.user.status == "active"` → else block & emit `AppNotice::AccountDisabled`.
3. Require a connectable membership. If the requested membership is unexpired and quota-exhausted, emit `AppNotice::PlanQuotaExhausted { planName }`. If no membership is connectable, use the first unexpired quota-exhausted membership for that notice when one exists. Other missing or inactive selections return `AppNotice::NoActivePlan`.
4. Check data quota: if `monthlyTrafficBytes > 0`, `used >= monthlyTrafficBytes`, and `trafficAccount.balanceBytes <= 0` → block & emit `AppNotice::PlanQuotaExhausted { planName }`.
5. Call `POST /v1/client/devices` with `{ membershipId: plan.membershipId, device: deviceMetadata }`:
   - Idempotent if this machine is already bound to `membershipId`.
   - Deduplicate local `devices` array by `id` AND by `(hwid, membershipId)` so re-binding never leaves duplicate rows.
   - If `DEVICE_LIMIT_EXCEEDED` → block connection & emit `AppNotice::DeviceLimitExceeded { planName, limit }`. **Keep user signed in.**
   - If `MEMBERSHIP_INACTIVE` → block connection & emit `AppNotice::PlanInactive`.

### 3.2 Unbind Device Without Logout (`unbindDevice`)
- Clicking **Unbind This Device** (with confirmation dialog) or **Unbind** on a remote device under a plan card:
  1. If `device.isCurrent` AND (`device.membershipId == null || device.membershipId == activeMembershipPlan.membershipId`) AND currently connected/running → **immediately stop System Proxy, TUN, and Mihomo kernel**.
  2. Call `DELETE /v1/client/devices/:id` (treating `404 DEVICE_NOT_FOUND` as idempotent success).
  3. Refresh account & devices silently.
  4. **Never log the user out**; they remain on Overview and can re-bind/connect later or switch to another plan.

### 3.3 Remote Kick Detection & Active Connection Guard
To detect when an admin or the user kicks this device from the web portal while connected:
1. **30-Second Active Heartbeat**: Runs only while authenticated AND (`systemProxyEnabled || tunModeEnabled`).
2. **15-Second-Throttled Window-Focus Sync**: When the main window regains focus (e.g. returning from web portal), run policy check if connected (or silent refresh if disconnected), throttled to once per 15s.
3. **Manual Refresh Trigger**: Clicking the **Refresh** button on the Account card immediately runs `evaluateActiveConnectionPolicyNow()` if connected.
4. **Strict Per-Plan Matching**:
   - `devices(for: membershipId)` **strictly filters** `device.membershipId == membershipId` (never falls back to legacy `membershipId == nil` records).
   - Policy check disconnects if:
     - `user.status != "active"` → `AppNotice::AutoDisconnectedAccountDisabled`
     - Connected membership unexpired and quota-exhausted, or no connectable membership and an unexpired quota-exhausted membership exists → `AppNotice::AutoDisconnectedQuotaExhausted { planName }`
     - Other missing / inactive / expired connected memberships → `AppNotice::AutoDisconnectedPlanExpired`
     - `plan` quota & traffic pack both exhausted → `AppNotice::AutoDisconnectedQuotaExhausted { planName }`
     - `plan.boundDeviceCount == 0 || !planDevices.any(|d| d.isCurrent)` → `AppNotice::AutoDisconnectedDeviceUnbound { planName }`
5. **Uncancellable Policy Teardown (`disconnectDueToPolicy`)**:
   - First stop/detach the heartbeat timer task.
   - Then spawn an independent uncancelled teardown sequence that **always completes all 3 steps**:
     1. Disable System Proxy (`persistPreference = false`)
     2. Disable TUN Mode (`persistPreference = false`, stops Helper Mihomo)
     3. Stop user-mode kernel if still running
     4. Emit the localized `AppNotice` banner (auto-dismisses after 5s).
   - Transient network errors during silent heartbeat are ignored so users are never falsely disconnected.

### 3.4 Hourly Subscription Auto-Sync
- While authenticated, run a background timer every **1 hour** to silently sync the active plan's subscription (`If-None-Match` ETag). If content changed (`200 OK`), hot-reload Mihomo without interrupting the user.
