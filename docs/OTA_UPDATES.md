# Serverless OTA Updates — Setup & Release Guide

Celestial Mail uses **GitHub Releases**, **GitHub Actions**, and **GitHub Pages** to deliver signed, tamper-resistant OTA updates with **zero dedicated backend servers**.

## Architecture

- **Packages:** GitHub Releases (`CelestialMail-Setup-<ver>.exe` for Windows x64, `CelestialMail-<ver>-x86_64.AppImage` for Linux x64, plus `SHA256SUMS.txt`).
- **Signed manifests:** GitHub Pages static JSON envelopes at:
  - `https://celestial-code-co.github.io/Celestial-Mail/updates/stable.json`
  - `https://celestial-code-co.github.io/Celestial-Mail/updates/beta.json`
  - `https://celestial-code-co.github.io/Celestial-Mail/updates/dev.json`
- **Client verification (Rust engine `rust/src/updates/`):**
  - Powered by audited maintained crates: **`ed25519-dalek`** (`verify_strict`), **`sha2`** (streaming SHA-256), **`subtle`** (`ConstantTimeEq`), **`semver`** (SemVer 2.0.0), **`url`** (strict URL validation), and **`reqwest`** (`hyper` + `native-tls`, TLS 1.2+ minimum, OS cert/hostname verification).
  - Verifies envelope format (`celestial-ota-v1`), **canonical Ed25519** signature over exact UTF-8 manifest bytes, key ID + revocation list + optional key rotation, channel match, release/expiry timestamps, monotonic anti-replay `sequence` + same-sequence version anti-substitution, `minimum_supported_version`, Rust engine compatibility, strict OS/arch/package matrix, duplicate-asset rejection, safe filenames, and SemVer+build anti-downgrade check.
  - Downloads in the background using **HTTPS-only** (no `https:// -> http://` redirects) with **strictly verified HTTP `Range` resume** (requires matching strong `ETag` + exact `Content-Range` total; mismatches discard `.part` and restart cleanly from byte 0) and a 512 MiB package cap.
  - Verifies SHA-256 + optional detached Ed25519 asset signature before non-destructive atomic promotion to `<storage>/Updates/staged/`. Tampered packages are immediately deleted without harming any previously verified staged package.
  - Atomic `state.json` persistence (`temp -> flush -> sync_all -> rename`), corrupt-state quarantine, RAII operation guard against overlapping updates, and **post-restart installation confirmation** (`scheduled` -> `installed` or `install_failed`).
  - Re-verifies SHA-256 immediately before launch (both in Rust and inside `apply_update_*.ps1` on Windows via `Get-FileHash -Algorithm SHA256`).
  - Never touches user mail databases, `.cst` containers, settings, accounts, or DPAPI/OS credentials.

## One-Time Maintainer Setup

1. **Generate an Ed25519 signing keypair** (locally, offline — never commit the private key!):
   ```bash
   node scripts/ota/sign_manifest.mjs keygen --out-dir ./ota-keys-local
   ```
   This writes:
   - `ota_ed25519_private.pem` (**SECRET** — store safely offline and in GitHub Secrets only).
   - `ota_ed25519_public.hex` (32-byte raw hex public key — safe to embed in client builds).

2. **Configure GitHub Repository Secrets & Variables** (Settings → Secrets and variables → Actions):
   - Secret `OTA_ED25519_PRIVATE_KEY_PEM`: full contents of `ota_ed25519_private.pem`.
   - Variable `OTA_PUBLIC_KEY_HEX`: contents of `ota_ed25519_public.hex` (64 lowercase/uppercase hex chars).
   - Variable `OTA_KEY_ID`: distinct identifier for the active key, e.g. `primary-2026-v2`.
   - Optional key-rotation variables (for zero-downtime rollover): `OTA_ROTATION_PUBLIC_KEY_HEX` and `OTA_ROTATION_KEY_ID` (must differ from `OTA_KEY_ID` and `OTA_PUBLIC_KEY_HEX`).
   - Optional revocation variable: `OTA_REVOKED_KEY_IDS` (comma-separated revoked IDs; must **never** contain the active `OTA_KEY_ID`).

3. **Security fail-safe & key-pair validation:**
   - Builds compiled without `CELESTIAL_UPDATE_PUBKEY_HEX` refuse to trust any update manifest (`has_trusted_key: false`). Never embed private keys inside application binaries or commit them to Git.
   - `ota-release.yml` runs a pre-flight `validate-signing-config` job (`node scripts/ota/sign_manifest.mjs validate-keypair`) that derives the Ed25519 public key from `OTA_ED25519_PRIVATE_KEY_PEM`, verifies it matches `OTA_PUBLIC_KEY_HEX` in constant time, rejects malformed/non-Ed25519 PEMs and weak keys, rejects duplicate rotation IDs, and rejects revoked active `OTA_KEY_ID`s—before building Windows/Linux artifacts and again during `sign_manifest.mjs sign --require-key-match`.

4. **Compromised key rotation procedure:**
   - Never reuse a compromised private key or its `OTA_KEY_ID`.
   - Generate a fresh Ed25519 keypair offline and assign a **distinct** `OTA_KEY_ID` (e.g., `primary-2026-v2`).
   - Put the compromised key's old ID in `OTA_REVOKED_KEY_IDS` (if any client binary ever trusted its public hex).
   - Never sign a bridge release using a compromised private key. If previously distributed clients trusted *only* the compromised key, they cannot safely transition via OTA and require an authenticated manual reinstall of a build compiled with the replacement `OTA_PUBLIC_KEY_HEX` and `OTA_KEY_ID`.

5. **Coordinated GitHub Pages deployment & concurrency:**
   - `ota-release.yml` splits `publish-release` (no Pages concurrency group, so release assets and signed manifests are always durably uploaded to GitHub Releases) from `deploy-pages` (shared `concurrency: { group: "pages", cancel-in-progress: false }`).
   - `static.yml` (on pushes to `main`) and `jekyll-gh-pages.yml` (`workflow_dispatch` only) share the same `pages` concurrency group and invoke [stage_pages_site.mjs](../scripts/ota/stage_pages_site.mjs).
   - **GitHub Actions concurrency limitation:** A `concurrency` group retains at most 1 running + 1 pending workflow run; burst traffic can supersede an older pending Pages deploy. Because `stage_pages_site.mjs` reconciles `updates/{stable,beta,dev}.json` from **both** live GitHub Pages **and** GitHub Releases metadata (picking the highest valid `sequence` per channel and failing closed on unexpected HTTP errors or malformed envelopes), the next `deploy-pages` or `static.yml` run restores every published channel automatically.
   - `stage_pages_site.mjs` stages allowlisted public files only (`index.html`, `README.md`, `PRIVACY_POLICY.md`, `THIRD_PARTY_NOTICES.md`, `_config.yml`, `.well-known/`), scans for forbidden file extensions (`.pem`, `.key`, `.rs`, `.dart`, `.mjs`, `.ps1`, `.yml`), and swaps `_site.staging` → `_site` only after all validations pass.

## Replay-Anchor Security & Threat Model

- **Supported OTA platforms:** **Windows** and **Linux** only. (macOS is outside OTA scope.)
- **Cross-platform OS trust-store backends (`KeyringAnchorTrustStore` via `keyring` v3):**
  - **Windows (`windows_credential_manager`):** Windows Credential Manager (DPAPI) via `windows-native`.
  - **Linux (`linux_secret_service`):** FreeDesktop Secret Service over D-Bus via `async-secret-service` + `async-io` + `crypto-rust` (pure Rust `zbus`, DH-encrypted in transit, invoked on a dedicated worker thread to avoid Tokio deadlocks; never uses ephemeral `linux-keyutils` session storage).
  - **Never falls back to disk:** If the OS backend is unavailable, locked, missing a default collection (e.g., headless Linux or WSL), or denies access, no key is ever placed beside `.replay_anchor.json`; `UpdateStatusSnapshot.anchor_protection_mode` honestly reports `"unauthenticated_local"` and `trust_store_error` surfaces the exact reason.
  - **Corrupted/ambiguous vault secrets** return `"vault_corrupted"` and lock fail-closed (never swallowed or overwritten).
  - **Policy enforcement:** When `require_authenticated_trust_store: true`—or whenever an existing `.replay_anchor.json` already carries an HMAC tag (`mac_hex`)—update checks, downloads, installs, and recovery fail closed if the OS vault is unavailable.
- **Durable recovery replay protection (`.recovery_ledger.json` + monotonic `recovery_generation`):**
  - Replaces reliance on the 64-entry `consumed_recovery_ids` tail with an append-only, HMAC-authenticated `.recovery_ledger.json` storing `SHA-256` hashes of every consumed `authorization_id` (plus operation `binding_hash`, `generation`, `channel`, and `mode`), pinned by exact SHA-256 digest and entry count inside the compact O(1)-size OS vault floor (`< 1 KiB`, comfortably under Windows Credential Manager's 2,560-byte limit).
  - Supports optional `expected_recovery_generation` binding; crashes between ledger write and vault commit keep state locked fail-closed while leaving the `authorization_id` permanently consumed.
  - `state.json` keeps only the recent 64-entry tail for diagnostics; evicted IDs remain permanently rejected via the vault-pinned ledger.
- **Threat model coverage:**
  - **Protected:** Accidental file corruption; crashes and torn writes (atomic temp + `sync_all` + rename); ordinary other OS users without access to the user's OS vault; attackers with write access solely to `<storage_dir>/Updates/` when the OS vault is active; replayed recovery authorizations (even past 64 recoveries or after wiping `state.json`/`.replay_anchor.json`/`.initialized`); tampered/deleted `.recovery_ledger.json`; caller-supplied artificially low or extreme (`> floor + 10_000`) sequence floors; old/expired/revoked-key/downgrade signed manifests.
  - **NOT protected (out of scope):** Local administrator/root attackers or malware executing as the same OS user with access to Credential Manager / Secret Service, hardware memory tampering, or simultaneously wiping both the OS vault and `<storage_dir>/Updates/`.
- **Safe recovery policy:** `authorize_state_recovery` requires `explicit_acknowledge_quarantine: true`, a non-empty `reason`, and a fresh one-time `authorization_id` nonce. Recovery **preserves** quarantined `*.corrupt-*` files and records `last_recovery_mode` as either `"signed_manifest"` (preferred — verified Ed25519 manifest meeting vault/installed floors) or `"external_trusted_floor"` (explicit bounded manual sequence floor).

## Publishing a Release

- **Stable:** `git tag v2.1.0 && git push origin v2.1.0`
- **Beta:** `git tag v2.1.0-beta.1 && git push origin v2.1.0-beta.1`
- **Developer:** `git tag v2.1.0-dev.1 && git push origin v2.1.0-dev.1`
- Or trigger **Actions → OTA Release & Signed Manifests → Run workflow**.

## Installation & Rollback

- **Windows (Inno Setup):** Runs a detached helper script that waits for `celestial_mail.exe` to exit, launches the verified installer with `/SILENT /CLOSEAPPLICATIONS /SUPPRESSMSGBOXES /NORESTART "/LOG=..."`, preserves `AppId` upgrades and user data, and restarts Celestial Mail.
- **Linux (AppImage):** Atomically backs up the current binary to `<name>.bak`, copies the verified AppImage with mode `0755`, renames into place, and supports restoring `.bak` via `rollback_appimage`. Non-AppImage installs display the exact verified package path and native `apt`/`dnf` upgrade command.
