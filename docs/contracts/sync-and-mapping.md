# Contracts SSOT Sync & Mapping Specification

## 1. Single Source of Truth (SSOT)

- **Canonical Source**: `/Users/danielssun/Projects/aurelix/packages/contracts` (`@aurelix/contracts`, Zod v4).
- **Generated Artifacts**: `contracts/` (`manifest.json`, `client-schemas.json`, `schemas.json`, `README.md`).
- **Sync Commands**:
  ```bash
  ./scripts/sync-contracts.sh          # Sync latest schemas
  ./scripts/sync-contracts.sh --check  # CI / pre-commit zero-drift gate
  ```
- **TypeScript Zero-Drift Integration**:
  - Frontend (`src/contracts/`) imports or validates wire payloads using `@aurelix/contracts` Zod schemas (or generated TS types directly derived from `contracts/client-schemas.json`), guaranteeing compile-time + runtime parity with Control.
- **Rust Wire DTOs (`crates/aurelix-service/src/dto.rs`)**:
  - All `serde` structs match `contracts/client-schemas.json` field names (`#[serde(rename_all = "camelCase")]`).
  - All enum fields must include an `#[serde(other)] Unknown` fallback so future Control enum additions never break older desktop builds.
  - Keep `AurelixApi` trait decoupled from raw wire DTOs so a `LocalDevAurelixApi` mock works identically offline/in unit tests.

---

## 2. Fixed Build-Time Endpoints (Non-User-Editable)

Injected via build-time environment variables (`.env` / CI secrets), never exposed as an editable server field in Settings or Login:

| Variable | Default Value | Usage |
| :--- | :--- | :--- |
| `AURELIX_API_BASE_URL` | `https://portal.aurelixes.com` | All `/v1/client/*` API calls & OAuth authorize base |
| `AURELIX_REGISTER_URL` | `https://portal.aurelixes.com/register` | Login page "Create account" external link |
| `AURELIX_PRICING_URL` | `https://portal.aurelixes.com/pricing` | Overview "Purchase Plan" & "Buy Traffic Pack" external links |
| `AURELIX_UPDATE_FEED_URL` | `https://releases.aurelixes.com/desktop/latest.json` | Tauri Updater manifest endpoint |

Use the corresponding `VITE_AURELIX_API_BASE_URL`, `VITE_AURELIX_REGISTER_URL`, and `VITE_AURELIX_PRICING_URL` names for frontend build-time overrides where the frontend consumes those values directly.

---

## 3. Control Client API Surface (`/v1/client/*`)

All requests include standard client headers:
- `X-Aurelix-Client-Version`: app semver (e.g. `1.0.0`)
- `X-Aurelix-Platform`: `windows` or `linux`
- `X-Aurelix-Arch`: `x86_64` or `aarch64`
- `Authorization: Bearer <accessToken>` (for authenticated endpoints)

### Endpoints

| Method & Path | Purpose | Key Contract Schema |
| :--- | :--- | :--- |
| `POST /v1/client/auth/login` | Email + password login with device metadata (`hwid`, `name`, `platform`, `osVersion`, `arch`) | `clientPasswordLoginRequestSchema`, `clientAuthTokensSchema` |
| `GET /v1/client/auth/oauth/authorize` | Browser OAuth entry (`provider`, `redirect_uri=aurelix://auth/callback`, `state`, `code_challenge`, `code_challenge_method=S256`) | — |
| `POST /v1/client/auth/oauth/exchange` | Exchange single-use `code` + `codeVerifier` + `device` for tokens | `clientOAuthExchangeRequestSchema`, `clientAuthTokensSchema` |
| `POST /v1/client/auth/refresh` | Refresh Token Rotation (single-use refresh token) | `clientRefreshTokenRequestSchema`, `clientAuthTokensSchema` |
| `POST /v1/client/auth/logout` | Revoke current refresh token session | — |
| `GET /v1/client/account` | Fetch user status, active/all memberships (with `deviceLimit`, `boundDeviceCount`, `usage`), credentials, and embedded `traffic` account | `clientAccountSummarySchema` |
| `GET /v1/client/traffic` | Fallback fetch for traffic pack balance & purchased packs if not embedded in `/account` | `clientTrafficAccountSchema` |
| `GET /v1/client/devices` | Fetch bound devices (`id`, `hwid`, `membershipId`, `name`, `platform`, `osVersion`, `arch`, `lastSeenAt`, `isCurrent`) | `clientDeviceListSchema` |
| `POST /v1/client/devices` | Bind current device HWID to a specific `membershipId` (idempotent if already bound; enforces per-plan `deviceLimit`) | `clientBindDeviceRequestSchema`, `clientBindDeviceResponseSchema` |
| `DELETE /v1/client/devices/:id` | Unbind a device slot **without** revoking the user's login session | — |
| `GET /v1/client/subscriptions/:membershipId` | Fetch Mihomo YAML profile with `ETag` / `If-None-Match` (`304 Not Modified`) and `Subscription-Userinfo` header parsing | — |

---

## 4. Structured Error Codes & Required Client Handling

Every error response `{ error: { code, message, ... } }` maps into a typed `AppNotice` (never displayed as raw hardcoded backend/English strings when a typed notice applies):

| HTTP Status / Code | Rust/TS Error Mapping | Required Behavior |
| :--- | :--- | :--- |
| `401 UNAUTHORIZED` / `INVALID_CREDENTIALS` | `invalidCredentials` (on login) / `sessionExpired` (on refresh failure) | On refresh failure, clear keyring session & return to LoginView |
| `401 TOKEN_REUSE_DETECTED` | `tokenReuseDetected` | Immediately disconnect, clear keyring session, return to LoginView with security notice |
| `403 DEVICE_LIMIT_EXCEEDED` / `409 DEVICE_LIMIT_EXCEEDED` | `deviceLimitExceeded(planName, limit)` | Block connection; **keep user signed in** so they can unbind an old device or switch plans |
| `403 MEMBERSHIP_INACTIVE` / `409 MEMBERSHIP_INACTIVE` | `planInactive` | Block connection; prompt to switch to an active plan |
| `404 DEVICE_NOT_FOUND` (on `DELETE /v1/client/devices/:id`) | Idempotent success | Remove device locally and silently refresh account & devices (no error banner) |
| `426 CLIENT_UPGRADE_REQUIRED` | `upgradeRequiredMessage` | Show persistent warning banner on Login & Overview |
| Network / timeout errors during background 30s heartbeat | Silent ignore | Never falsely disconnect the user on transient network blips |
