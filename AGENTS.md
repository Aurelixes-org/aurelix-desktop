# AGENTS.md — Aurelix Desktop

## Authorization

Get explicit user authorization before creating, editing, or deleting files or starting implementation. For questions, symptoms, design discussions, and exploratory requests, investigate read-only, explain the findings, propose a concrete plan, and wait for approval.

Development, optimization, and fixes end at implementation and verification. Git mutations and releases require explicit authorization. Use the user's latest instruction to determine scope.

## Project boundaries

- Support Windows 10/11 and Linux (X11/Wayland), both x64 and arm64. Match [Aurelix for macOS](../aurelix-apple) 1:1 in features, UX, state transitions, and visuals, using native equivalents where platform conventions require them.
- Use Tauri v2, Rust, React 19, TypeScript, Vite, and the official unmodified Mihomo kernel. Keep Electron, a bundled Node.js runtime, and macOS-only APIs out of production.
- Keep JS/YAML chained overrides (Merge/Script), CSS theme injection, WebDAV sync, multi-kernel switching, and complex rule editing outside v1.
- Start every project directory name with a lowercase letter at every nesting level. The root `.agents` directory is an exception for Codex skill discovery. Keep server URLs fixed at build time.
- Treat `contracts/` as generated and use the canonical `@aurelix/contracts` schemas or synced types verified against `contracts/client-schemas.json`. Sync after Control contract changes with `./scripts/sync-contracts.sh`.

## Cross-cutting rules

- **Network recovery.** Atomically snapshot OS proxy and DNS before their respective mutations. Restore on disable, exit, and recovery from stale snapshots while preserving manual edits. On quit, complete restoration and stop both helper and user-mode kernel processes synchronously. Handle every restoration and teardown error.
- **UI and i18n.** Reuse the web Vantage tokens directly. Resolve all user-facing text, including tray copy, in `src/i18n/` (`zh-Hans` and `en`). Emit typed Rust notices/errors as tagged `AppNotice` values (`{ kind, ...params }`) and keep internal terminology out of user-facing copy.
- **Streams.** Isolate high-frequency traffic, connections, and logs from full-window React renders. Run the connections stream only while its page is mounted and visible.
- **Diagnostics.** Log key transitions and every error path via the unified diagnostic APIs using structured `[scope]` and operation context. Log the original error before mapping it or discarding a background failure. Redact passwords, access/refresh tokens, PKCE verifiers, Authorization headers, and raw subscription credentials.
- **Diagnostic switch.** Rust uses `aurelix_shared::diag`: `AURELIX_DEBUG_LOG` (`1/true/on` or `0/false/off`) overrides the Settings preference `preferences.debugLog`, which defaults on in debug/dev and off in release. Frontend `diagInfo`, `diagWarn`, and `diagError` follow `desktop.debugLog ?? import.meta.env.DEV`. Kernel children inherit stderr when diagnostics are enabled.

## Engineering hygiene & SSOT rules

- **External endpoints & single source of truth.** Centralize all external domains, API base URLs, portal/register/pricing links, updater manifest URLs, OAuth deep-link schemes/redirect URIs, VPN direct-bypass/DNS allowlist domains, and release-script default hosts into `config/endpoints.json` (exposed to Rust via `crates/aurelix-shared/src/endpoints.rs` and `crates/aurelix-shared/src/defaults.rs`, and synced to `src-tauri/tauri.conf.json` via `scripts/sync-endpoints.mjs`). Do not scatter hardcoded endpoints across business logic, UI views, Tauri manifests, or release scripts; when adding or changing an endpoint, edit only the single source and keep all consumers in sync.
- **Discoverable types & file organization.** Grouping tightly related small models in one file is fine, but never tuck unrelated domain types (such as preference enums like `Language` or `Theme`, or account models) into unrelated aggregate files (such as proxy or rules modules). Place standalone public types in domain-matching modules or dedicated files so developers can locate them directly by filename or type name.
- **Shared defaults, protocol constants & workspace build config.** Extract stateless shared instances (e.g. default HTTP client configuration, serializer helpers) and recurring network/protocol/routing literals (e.g. `DIRECT`, `PROXY`, `REJECT`, default proxy port `DEFAULT_PROXY_PORT`, DNS/Fake-IP defaults, TUN interface name, and background intervals) into shared constants or modules (`crates/aurelix-shared/src/defaults.rs` for Rust, `src/stores/` or `src/lib/` for TypeScript) rather than re-instantiating or repeating magic strings across files. Keep shared build metadata and dependency versions in root `Cargo.toml` (`[workspace.package]` / `[workspace.dependencies]`), `package.json`, and `tsconfig.json` instead of copy-pasting them across crates or sub-configs.
- **Preserve i18n & design token boundaries.** Never regress existing centralization: route all user-facing copy (including tray menus and `AppNotice` messages) through `src/i18n/` (`zh-Hans` and `en`) with no hardcoded UI strings in logic or components, and derive all colors, radii, spacing, and typography from `src/styles/vantage-tokens.css` rather than scattering raw hex/pixel values in views.

## Read only for matching tasks

| When the task touches | Read before proceeding |
| --- | --- |
| Kernel, controller IPC, or subscription reload | [Architecture §2](docs/architecture/overview.md#2-mihomo-control-plane-cratesmihomo-core) |
| Proxy, TUN, DNS, helper, watchdog, tray, or quit | [Architecture §§2–4 and 6](docs/architecture/overview.md) for the affected lifecycle |
| Node latency and physical DNS | [Architecture §5](docs/architecture/overview.md#5-direct-physical-nic-node-latency-prober-cratesmihomo-coresrclatencyrs) |
| UI, theme, localized copy, or interactions | [Vantage and UI specification](docs/ui/layout-and-features.md) |
| OAuth, keyring, account/device eligibility, plan selection, focus/refresh policy, or disconnect enforcement | [Auth and device policy](docs/security/auth-and-devices.md) |
| Control API, endpoints, wire DTOs, or generated schemas | [Contract sync and mapping](docs/contracts/sync-and-mapping.md) |

## Verification

- Rust workspace: `cargo test --workspace` when Rust crates exist or change.
- Frontend: `npm run lint && npm run typecheck && npm run build` when frontend code exists or changes.
- Contracts: `./scripts/sync-contracts.sh --check` when contract files or sync scripts are touched and in the applicable CI checks.
