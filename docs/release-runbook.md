# Aurelix Desktop Release Runbook

Standard operating procedure for building, signing, publishing, and rolling back **Aurelix Desktop** (Windows & Linux, x64 & arm64).

---

## 1. Release Model & Single Source of Truth

- **Development branch**: `main`
- **Production release branch**: `release`
- **Version source of truth**: `package.json` → `"version"` (strict SemVer `X.Y.Z`, no leading `v`).
- **Automated trigger**: `.github/workflows/release.yml` listens to `push` on `release` when `package.json` is modified, and runs a `check-version` gate:
  - Only when `package.json`'s `version` field actually changes compared to `github.event.before` (or on the initial push creating `release`) does the pipeline run `verify` → `build` → `publish`.
  - Pushing commits to `release` without changing `package.json.version` skips release jobs cleanly.
  - During CI build, `package.json.version` is automatically synced into `Cargo.toml` and `src-tauri/tauri.conf.json`.
- **Manual fallback**: GitHub Actions → **Release Desktop (Linux & Windows)** → **Run workflow** (`workflow_dispatch`, optional version override; defaults to `package.json.version`).

---

## 2. Target Build Matrix & Bundled Assets

| Target | Runner | Installers | Updater Artifact |
|---|---|---|---|
| `linux-x86_64` | `ubuntu-22.04` | `.deb`, `.rpm`, `.AppImage` | All three packages and their `.sig` files |
| `linux-aarch64` | `ubuntu-22.04-arm` | `.deb`, `.rpm`, `.AppImage` | All three packages and their `.sig` files |
| `windows-x86_64` | `windows-latest` | NSIS `*-setup.exe`, `.msi` | Both installers and their `.sig` files |
| `windows-aarch64` | `windows-11-arm` | NSIS `*-setup.exe`, `.msi` | Both installers and their `.sig` files |

Every bundle automatically includes:
- `aurelix-core` / `aurelix-core.exe` — Official unmodified Mihomo `v1.19.35` fetched & SHA-256 verified by `scripts/fetch-mihomo.sh`.
- `aurelix-helper` / `aurelix-helper.exe` — Privileged TUN helper service compiled & staged by `scripts/prepare-helper-sidecar.mjs`.
- `aurelix-watchdog` / `aurelix-watchdog.exe` — Unprivileged network recovery sidecar, staged by the same script.
- `resources/GeoSite.dat` & `resources/GeoIP.dat` — Bundled geodata copied into data directories on first kernel start for offline instant startup.

---

## 3. Required GitHub Repository Secrets & Variables

Configure under **GitHub Repo → Settings → Secrets and variables → Actions → Repository secrets** (do **not** place in an Environment unless the workflow is updated to reference that environment):

| Name | Kind | Required | Purpose |
|---|---|---|---|
| `TAURI_SIGNING_PRIVATE_KEY` | Secret | Yes | Tauri Updater minisign private key matching `src-tauri/tauri.conf.json` `plugins.updater.pubkey` |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Secret | Optional | Passphrase if the signing key is password-protected (omit if empty) |
| `R2_ACCOUNT_ID` | Secret | Yes | Cloudflare Account ID for `https://<id>.r2.cloudflarestorage.com` |
| `R2_BUCKET` | Secret | Yes | Cloudflare R2 bucket name (bound to custom domain `releases.aurelixes.com`) |
| `R2_ACCESS_KEY_ID` | Secret | Yes | R2 S3 API Token Access Key ID (`Object Read & Write` scoped to `R2_BUCKET`) |
| `R2_SECRET_ACCESS_KEY` | Secret | Yes | R2 S3 API Token Secret Access Key |
| `R2_PUBLIC_BASE_URL` | Variable | Optional | Public download base URL (defaults to `https://releases.aurelixes.com`) |

> **Security Rule**: Never commit `TAURI_SIGNING_PRIVATE_KEY` or R2 credentials into Git.

---

## 4. Cloudflare R2 Object Layout & Retention Policy

All release artifacts are hosted on **Cloudflare R2** (not Cloudflare Pages, which has a 25 MB file limit):

```text
<R2_BUCKET>/
└── desktop/
    ├── latest.json                         # Cache-Control: no-cache, no-store, must-revalidate
    ├── v0.1.0/
    │   ├── Aurelix_0.1.0_amd64.deb         # Cache-Control: public, max-age=31536000, immutable
    │   ├── Aurelix_0.1.0_amd64.AppImage
    │   ├── Aurelix_0.1.0_amd64.AppImage.sig
    │   ├── Aurelix_0.1.0_x64-setup.exe
    │   ├── Aurelix_0.1.0_x64-setup.exe.sig
    │   └── ...
    └── v0.1.1/
        └── ...
```

- **Public URLs**:
  - Updater manifest: `https://releases.aurelixes.com/desktop/latest.json`
  - Versioned installers: `https://releases.aurelixes.com/desktop/v<version>/<filename>`
- **Manifest publication**: Upload all versioned installers and signatures first, then replace `desktop/latest.json` with one object upload. Every updater URL points directly to the R2 public endpoint.
- **Retention**: `scripts/publish-release-r2.mjs --keep 10` lists all `desktop/v*/` folders, sorts by SemVer descending, keeps the **latest 10 versions**, and deletes all objects belonging to older versions.
- **GitHub Release**: Published in parallel with tag `v<version>` pointing to the `release` branch commit.

---

## 5. Standard Release Procedure (SOP)

Follow the [release authorization rules](../.agents/skills/desktop-release/SKILL.md#authorization) before starting this procedure.

### Step 1: Pre-release Checks on `main`
```bash
./scripts/sync-contracts.sh --check
cargo test --workspace
npm run typecheck && npm run build
node scripts/publish-release-r2.mjs --self-test
```

### Step 2: Bump Version in `package.json`
Update `"version"` in `package.json` on local `main` and commit the version bump (e.g., `0.1.0` → `0.1.1`).
```bash
git add package.json
git commit -m "chore: bump version to 0.1.1"
```

### Step 3: Merge `main` into `release` and Push
```bash
git checkout release
git pull origin release
git merge --ff-only main
git push origin release
git checkout main
```
*(For the very first release when `release` does not exist yet: `git checkout -b release main && git push -u origin release && git checkout main`.)*

### Step 4: Monitor CI & Verify Live Endpoints
1. Watch **GitHub Actions → Release Desktop (Linux & Windows)** until `check-version`, `verify`, all 4 `build` jobs, and `publish` turn green.
2. Verify the live updater manifest:
   ```bash
   curl -fsSL https://releases.aurelixes.com/desktop/latest.json
   ```
   Confirm `version` matches and that each architecture (`x86_64`, `aarch64`) has entries for Linux AppImage (`linux-<arch>`), Debian (`linux-<arch>-deb`), RPM (`linux-<arch>-rpm`), Windows NSIS (`windows-<arch>-nsis`), and Windows MSI (`windows-<arch>-msi`). Each entry needs a valid `url` and `signature`. The original Windows keys (`windows-<arch>`) continue to serve NSIS to older clients.
3. From the previous supported client, use **Settings → Check for Updates**. Verify that Linux `.deb` and `.rpm` and Windows NSIS and MSI show in-app progress, verify the package, restore network settings, and open the appropriate installer for confirmation. Verify that Linux AppImage updates in place and relaunches. With a failed download or signature verification, confirm the client keeps its connection and displays an error.

---

## 6. Rollback Procedure

Because R2 retains the previous 9 versions under `desktop/v<prev>/`:
1. **Immediate Updater Rollback**: Re-run `scripts/publish-release-r2.mjs` against the previous version's artifacts (downloaded from its GitHub Release `v<prev>`), or upload the previous `latest.json` to `desktop/latest.json` (`Cache-Control: no-cache`). Existing clients will immediately stop being offered the broken version.
2. **Forward Fix (Preferred)**: Fix the regression on `main`, bump `package.json` patch version (`X.Y.(Z+1)`), merge to `release`, and push to publish a clean replacement release.

---

## 7. Local First-Launch Reset for QA

Before testing an installer or dev build from a clean slate:
```bash
pnpm run reset                 # Auto-detects Linux or Windows; wipes caches, keyring, prefs, and helper
pnpm run reset -- --keep-helper # Keeps installed helper service, resets user state only
```
