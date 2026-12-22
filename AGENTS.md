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
