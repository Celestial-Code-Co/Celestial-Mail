# Serverless OTA Updates — Setup & Release Guide

Celestial Mail uses **GitHub Releases**, **GitHub Actions**, and **GitHub Pages** to deliver signed, tamper-resistant OTA updates with **zero dedicated backend servers**.

## Architecture

- **Packages:** GitHub Releases (`CelestialMail-Setup-<ver>.exe` for Windows x64 — currently **unsigned** — `CelestialMail-<ver>-x86_64.AppImage` for Linux x64, plus `SHA256SUMS.txt`).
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
  - Re-verifies SHA-256 immediately before launch (both in Rust and inside `apply_update_*.ps1` on Windows by holding an open `FileShare.Read` `FileStream` on the immutable snapshot under `Updates/pending_install/`, computing SHA-256 directly from that handle via `[System.Security.Cryptography.SHA256]::Create()`, and keeping the handle open across verification and `Start-Process` launch).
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
   - `parse_trusted_key_config` (Rust) and `scripts/ota/sign_manifest.mjs` (Node.js) enforce identical key-identity and revocation rules:
     - Key IDs must be 1..=128 ASCII bytes with no whitespace or control characters.
     - Both `OTA_KEY_ID` / `CELESTIAL_UPDATE_KEY_ID` **and** `OTA_ROTATION_KEY_ID` / `CELESTIAL_UPDATE_ROTATION_KEY_ID` are rejected if listed in `OTA_REVOKED_KEY_IDS` / `CELESTIAL_UPDATE_REVOKED_KEY_IDS`.
     - Rotation public key material must differ from the primary public key, and rotation key ID must differ from the primary key ID.
     - Compile-time key configuration errors are surfaced in `UpdateStatusSnapshot.last_error` / `message` and lock updates fail-closed.
   - `ota-release.yml` separates public metadata validation from private-key validation: `validate-public-config` validates repository-level public key variables (`node scripts/ota/sign_manifest.mjs validate-keypair --public-only --github-output "$GITHUB_OUTPUT"`) outside `ota-production` and exports the single authoritative validated public metadata source (`public_key_hex`, `key_id`, `rotation_public_key_hex`, `rotation_key_id`, `revoked_key_ids`). Validation-only runs (`publish_release=false`) never enter `ota-production` or require `OTA_ED25519_PRIVATE_KEY_PEM`.
   - For publishing runs (`publish_release=true`), `validate-signing-config` runs inside the `ota-production` GitHub environment, verifies correspondence between `OTA_ED25519_PRIVATE_KEY_PEM` and the validated public metadata (and detects drift against environment variables), rejects malformed/non-Ed25519 PEMs and weak keys, rejects duplicate rotation IDs/keys, and rejects revoked primary or rotation key IDs—before `publish-release` executes, and again during `sign_manifest.mjs sign --require-key-match` and `sign_manifest.mjs verify-manifest`.
   - `OTA_ED25519_PRIVATE_KEY_PEM` is scoped strictly to `validate-signing-config` and `publish-release` (both inside the `ota-production` environment). `publish-release` also cross-checks against drift between `validate-public-config` and `ota-production`.
   - **Recommended GitHub environment protection:** Configure required reviewers and branch/tag protection rules on the `ota-production` environment in GitHub **Settings → Environments**. (`windows-signing` is not used by the current unsigned release workflow and is only needed if optional Authenticode signing is configured separately in the future.)

4. **Planned key rotation procedure (zero downtime):**
   1. Generate a fresh Ed25519 keypair offline (`node scripts/ota/sign_manifest.mjs keygen --out-dir ./ota-rotation-local`).
   2. Set `OTA_ROTATION_PUBLIC_KEY_HEX` and a distinct `OTA_ROTATION_KEY_ID` (e.g., `secondary-2027-v1`) in GitHub repository variables.
   3. Release a bridge version signed with the current active primary key so clients embed both the primary and rotation public keys.
   4. Promote the new key to `OTA_PUBLIC_KEY_HEX`, `OTA_KEY_ID`, and `OTA_ED25519_PRIVATE_KEY_PEM` (moving the retired key ID into `OTA_REVOKED_KEY_IDS` only after the previous key is no longer used to sign any release).
   5. Run the **OTA Signing Key Validation** workflow (`ota-key-validation.yml`) to confirm the private key matches `OTA_PUBLIC_KEY_HEX` and neither active nor rotation key IDs are revoked.

5. **Compromised key incident-response & recovery procedure:**
   - Immediately revoke access to the compromised GitHub Secret/environment and rotate `OTA_ED25519_PRIVATE_KEY_PEM` offline.
   - Never reuse a compromised private key or its `OTA_KEY_ID`.
   - Generate a fresh Ed25519 keypair offline and assign a **distinct** `OTA_KEY_ID` (e.g., `primary-2027-v2`).
   - Add the compromised key's ID to `OTA_REVOKED_KEY_IDS` (if any client binary ever trusted its public hex).
   - Audit recent GitHub Releases and Pages manifests for unauthorized envelopes (`sign_manifest.mjs verify-manifest`).
   - Never sign a bridge release using a compromised private key. If previously distributed clients trusted *only* the compromised key, they cannot safely transition via OTA and require an authenticated manual reinstall of a build compiled with the replacement `OTA_PUBLIC_KEY_HEX` and `OTA_KEY_ID`.

6. **Coordinated GitHub Pages deployment & concurrency:**
   - `ota-release.yml` splits `publish-release` (no Pages concurrency group, so release assets and signed manifests are always durably uploaded to GitHub Releases) from `deploy-pages` (shared `concurrency: { group: "pages", cancel-in-progress: false }`).
   - `static.yml` (on pushes to `main`) and `jekyll-gh-pages.yml` (`workflow_dispatch` only) share the same `pages` concurrency group and invoke [stage_pages_site.mjs](../scripts/ota/stage_pages_site.mjs).
   - **Required GitHub repository owner setting:** GitHub Pages must be configured under **Settings → Pages → Source → GitHub Actions** before any Pages deployment workflow can publish manifests.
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

## Version & Build-Number Synchronization

`celestial_mail/pubspec.yaml` (`version: <semver>+<build>`) is the **single authoritative source** for the application version and monotonic build number.

Before releasing a new version, increment **all three** files together:
1. `celestial_mail/pubspec.yaml`: `version: X.Y.Z+B` (note: `msix_config.msix_version` keeps a 4th component of `0` as required by Microsoft Store MSIX).
2. `rust/src/updates/manifest.rs`: `APP_VERSION = "X.Y.Z"` and `APP_BUILD_NUMBER = B`.
3. `packaging/windows/CelestialMail.iss`: `MyAppVersion "X.Y.Z"` and `MyAppFullVersion "X.Y.Z.B"` (using numeric core `X.Y.Z` without prerelease suffix for `VersionInfoVersion`).

Verify synchronization locally or in CI:
```bash
node scripts/ota/check_version_sync.mjs --repo-root .
node scripts/ota/check_version_sync.mjs --repo-root . --tag v2.0.0 --build 1
```
`ota-release.yml` never uses `GITHUB_RUN_NUMBER` as the application build number (only as the monotonic anti-replay manifest `sequence` counter). Both tag pushes (`v*`) and manual `workflow_dispatch` runs fail closed if the requested tag, version, or build number disagrees with `celestial_mail/pubspec.yaml`, `manifest.rs`, or `CelestialMail.iss`.

## Windows Release Signing Status (Currently Unsigned)

Celestial Mail 2.0.0 is released on Windows without a CA-trusted Authenticode code-signing certificate:

- **Unsigned binaries:** The Windows installer (`CelestialMail-Setup-<ver>.exe`), executable (`celestial_mail.exe`), and engine DLL (`celestial_mail_engine.dll`) are currently **unsigned** (no Windows Authenticode signature). Neither `WINDOWS_SIGNING_CERT_PFX_BASE64` nor `WINDOWS_SIGNING_CERT_PASSWORD` is required by `ota-release.yml`, and publication does **not** depend on the `windows-signing` environment.
- **Expected Windows warnings:** Because the installer and executable are unsigned, Windows may display an **unknown-publisher** or **Microsoft Defender SmartScreen** warning during download, installation, or first launch.
- **SHA-256 checksums:** Every release generates and verifies SHA-256 checksums (`SHA256SUMS.txt` on GitHub Releases, plus workflow checksums `SHA256SUMS-windows-unsigned.txt`). Users can verify the downloaded installer with PowerShell:
  ```powershell
  Get-FileHash -Algorithm SHA256 .\CelestialMail-Setup-2.0.0.exe
  ```
  and compare the output against `SHA256SUMS.txt`. Note that matching a checksum published alongside the release helps detect accidental corruption or partial downloads, but it does **not** provide independent CA-verified publisher identity or suppress SmartScreen warnings.
- **Ed25519 OTA update authentication:** Subsequent in-app OTA updates **still require mandatory Ed25519 signature authentication** over the canonical manifest and detached SHA-256 asset digests, along with trusted key ID / rotation / revocation checks, monotonic sequence anti-replay, anti-rollback protection, download integrity checks, and staged verification before launch.
- **Important security limitation:** Ed25519 OTA authentication protects updates fetched *after* installation (assuming the installed client contains the legitimate pinned public key). It does **not** eliminate the risks associated with downloading and running the **initial unsigned Windows installer**—users must trust the GitHub Release distribution channel for initial installation, and an attacker able to tamper with an unverified initial installer before install could replace the embedded public key.

### Optional Future Authenticode Signing (Separate, Not Required)

Authenticode signing tooling remains available separately for future signed releases without changing the OTA architecture:

- [sign_windows.ps1](../scripts/ota/sign_windows.ps1) supports `check-config`, `sign-file`, `sign-release-dir`, and `verify-file` using `signtool.exe` (SHA-256 + RFC 3161 timestamp + `signtool verify /pa /all /v`) with temporary in-memory/store import and guaranteed cleanup in `finally` (never passing `/p` on the `signtool.exe` command line).
- `check-config` verifies private-key presence, UTC validity, Code Signing EKU (`1.3.6.1.5.5.7.3.3`), Key Usage (`DigitalSignature` when present), Subject/Issuer, RFC 3161 timestamp URL syntax, and `X509Chain` trust status.
- [CelestialMail.iss](../packaging/windows/CelestialMail.iss) keeps optional signing gated behind `#ifdef SignUninstaller` (`/DSignUninstaller=1` + `/Scelestial_signtool=...`). Normal unsigned builds omit those flags.
- [test_sign_windows.ps1](../scripts/ota/test_sign_windows.ps1) continues to validate the optional signing script using ephemeral in-memory self-signed test certificates.
- If a CA-trusted certificate is acquired in the future, configure these optional GitHub Actions Secrets / Variables (under a separate `windows-signing` environment/workflow):
  - Secret `WINDOWS_SIGNING_CERT_PFX_BASE64`: Base64-encoded PKCS#12 (`.pfx`) code-signing certificate.
  - Secret `WINDOWS_SIGNING_CERT_PASSWORD`: Password protecting the `.pfx` archive.
  - Variable `WINDOWS_SIGNING_TIMESTAMP_URL` *(optional)*: RFC 3161 timestamp URL (defaults to `http://timestamp.digicert.com`).

Local Authenticode inspection command (reports `NotSigned` on unsigned builds):
```powershell
Get-AuthenticodeSignature releases\windows\CelestialMail-Setup-2.0.0.exe
```
Or, when verifying a future signed build with `signtool.exe`:
```powershell
pwsh scripts/ota/sign_windows.ps1 -Mode verify-file -FilePath releases\windows\CelestialMail-Setup-2.0.0.exe
```

## Windows Filesystem & Reparse-Point Security

`rust/src/updates/fs_safety.rs` enforces handle-bound validation on OTA directories and files:
- **Windows:** Opens paths with `FILE_FLAG_OPEN_REPARSE_POINT` and inspects `GetFileInformationByHandleEx(FileAttributeTagInfo)` on the live handle. Rejects NTFS junctions (`0xA0000003`), symbolic links (`0xA000000C`), all name-surrogate reparse points (`tag & 0x20000000`), `APPEXECLINK` (`0x8000001B`), and unknown tags. Allows legitimate in-place Cloud Files / OneDrive placeholders (`CLOUD`..`CLOUD_F`, `ONEDRIVE`), NTFS deduplication (`DEDUP`), and WOF/CompactOS (`WOF`)—reopening with `(volume_serial, file_index)` identity verification to prevent TOCTOU swaps.
- **Unix:** Preserves `O_NOFOLLOW` (and `O_DIRECTORY` for directory checks) with `fstat` verification.
- The detached Windows updater script (`apply_update_*.ps1`) also verifies `.LinkType` and queries `fsutil.exe reparsepoint query` when `FILE_ATTRIBUTE_REPARSE_POINT` is set.

## Legacy Compatibility Notes & Platform Status

- **Legacy v1 HMAC compatibility limitation:** Existing v1 anchor/ledger envelopes (`celestial-anchor-v1`, `celestial-recovery-ledger-v1`) use legacy HMAC input without explicit domain separation so existing v1-to-v2 migrations continue to verify cleanly. All v2 records (`celestial-anchor-v2`, `celestial-recovery-ledger-v2`, `VaultFloorV2`) enforce strict domain separation, `#[serde(deny_unknown_fields)]`, hash chaining, and vault digest pinning.
- **Platform support & macOS Keychain limitation:** Windows x64 is the primary release target. Linux x64 (Secret Service / AppImage) and macOS (`flock` lock validation / OTA target rejection) are validated via `.github/workflows/ota-native-validation.yml` and must not be declared production-ready from Windows-only testing. Although `rust/Cargo.toml` includes `keyring` (`apple-native`) on macOS for general account credentials (`CredentialVault`), `KeyringAnchorTrustStore` is intentionally compiled only for Windows (Credential Manager) and Linux (Secret Service); on macOS it reports `unauthenticated_local` / `unavailable` and returns an error instead of falling back to disk. Windows and Linux keyring tests do **not** validate macOS Keychain.

## Safe OTA Testing & Verification

Verify a signed manifest and its assets offline before publishing:
```bash
node scripts/ota/sign_manifest.mjs verify-manifest \
  --manifest updates/stable.json \
  --public-key-hex <64-hex> \
  --key-id <active-key-id> \
  --expected-channel stable \
  --expected-version 2.0.0 \
  --expected-build 1 \
  --assets-dir dist
```
Test live OTA end-to-end flows only in an isolated staging/prerelease environment and a clean VM—never against a user's primary installation or real mail data.

## Publishing a Release

- **Stable:** `git tag v2.1.0 && git push origin v2.1.0` (only after bumping `pubspec.yaml`, `manifest.rs`, and `CelestialMail.iss`)
- **Beta:** `git tag v2.1.0-beta.1 && git push origin v2.1.0-beta.1`
- **Developer:** `git tag v2.1.0-dev.1 && git push origin v2.1.0-dev.1`
- Or trigger **Actions → OTA Release & Signed Manifests → Run workflow** with `publish_release: false` (default) for a safe **validation-only** run that builds the unsigned Windows installer and Linux AppImage, runs `validate-release-artifacts` (hashes, secret-leak scan, ephemeral Ed25519 manifest round-trip), and skips `validate-signing-config`, `publish-release`, and `deploy-pages`. Only set `publish_release: true` when intentionally authorizing public release creation (with mandatory `ota-production` Ed25519 signing) and GitHub Pages deployment.
- The published GitHub Release contains `CelestialMail-Setup-<ver>.exe` (unsigned Windows x64 installer), `CelestialMail-<ver>-x86_64.AppImage` (Linux x64), `SHA256SUMS.txt`, and the Ed25519-signed `<channel>.json` manifest (also reconciled and deployed to GitHub Pages).

## Installation & Rollback

- **Windows (Inno Setup):** Runs a detached helper script that waits for `celestial_mail.exe` to exit, launches the verified installer with `/SILENT /CLOSEAPPLICATIONS /SUPPRESSMSGBOXES /NORESTART "/LOG=..."`, preserves `AppId` upgrades and user data, and restarts Celestial Mail.
- **Linux (AppImage):** Atomically backs up the current binary to `<name>.bak`, copies the verified AppImage with mode `0755`, renames into place, and supports restoring `.bak` via `rollback_appimage`. Non-AppImage installs display the exact verified package path and native `apt`/`dnf` upgrade command.
