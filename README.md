# CELESTIAL Mail (Windows Desktop — Flutter + Rust)

CELESTIAL Mail is a local-first Windows desktop email client combining a Flutter/Riverpod UI with a native Rust backend (`celestial_mail_engine.dll`) for IMAP, POP3, SMTP, OAuth 2.0 (XOAUTH2), SQLite persistence, and Windows Credential Manager (`DPAPI`) secret storage.

## Architecture Overview

- **Frontend (`celestial_mail/`)**: Flutter + Dart + Riverpod UI for `Mail`, local `Contacts`, `Calendar`, `Tasks`, and `Settings`.
- **FFI Bridge**: Handwritten C ABI JSON bridge across `rust/src/api/ffi.rs` and `celestial_mail/lib/core/rust/native_mail_service.dart`.
- **Native Engine (`rust/`)**:
  - Protocols: `async-imap` (TLS, port 143 STARTTLS, XOAUTH2, RFC 6154 SPECIAL-USE folders, resumable backward history backfill, server-side flags/move/delete mirroring), raw POP3 over TLS/TCP with UIDL deduplication, `lettre` SMTP (implicit TLS, STARTTLS, XOAUTH2).
  - Storage (`rust/src/storage/db.rs`): SQLite (`WAL`, FTS5 index, migrations, calendars, calendar events, tasks, outbox, settings, scoped attachment/tag hydration).
  - Security (`rust/src/authentication/`): Windows Credential Manager (`keyring` DPAPI) for passwords, OAuth token bundles, and previously saved optional provider secrets; serialized per-account OAuth token refresh.
  - Attachments (`rust/src/attachments/attachment_manager.rs`): Sanitized extraction to `<storage_dir>/Attachments/`.

## Appearance, Storage, and Import

- **Appearance**: Exactly Light and Dark are available. Dark uses the AMOLED palette and is the default for new installations. Existing Light remains Light; prior Dark, AMOLED Black, and System preferences resolve to Dark.
- **Windows storage**: The default data root is `%USERPROFILE%\Documents\CELESTIAL Mail`. SQLite lives in `Data\celestial_mail.db`; attachments, downloads, imports, exports, and backups use their corresponding sibling directories. A saved custom root must remain available at startup; reconnect its drive or restore the folder rather than allowing the app to create an empty replacement.
- **Mail import**: EML, MBOX, Apple EMLX, and Maildir messages are imported into a local archive account. Outlook, Thunderbird, eM Client, Windows Mail, and Apple Mail sources use supported exports or detected mail files. Native PST import is not implemented; OST is out of scope; MSG and eM Client internal databases are not read directly. Export supported mail as EML or MBOX first. Existing configured IMAP accounts can be synchronized without copying credentials. Application settings and credentials are not imported.
- **Backups**: Database backup/restore uses SQLite's online backup API. A standalone database backup does not include attachment files.
- **Native `.cma` archives**: Version 1 uses a POSIX USTAR container with a versioned JSON manifest, an online SQLite snapshot, and attachment files. Payload lengths, CRC-32 values, portable attachment references, and SQLite integrity are checked. Export stages and validates before finalizing; import revalidates while extracting, then adds messages, folders, tags, flags, and attachments to the disabled **Local Mail Archive** account. Stable imported IDs make retries skip messages already added. Source credentials and app settings are not imported. Imported mail can be browsed and searched in the regular mail interface. Archives are not encrypted. Opening an archive as a separate read-only workspace and restoring individual messages are not implemented.
- **Attachment compression**: Compose can package multiple attached files into a streamed ZIP archive using Windows .NET compression. Original files are retained and the UI reports measured size savings or growth. Individual PDF/JPEG/PNG recompression and quality controls are not implemented.
- **Unimplemented formats and features**: Direct PST import/export, automatic retention and deletion, sender/recipient photo retrieval, provider contact synchronization, provider calendar synchronization, and Apple Account browser authorization for iCloud are not implemented. Contacts imported from supported sources and contacts created in the app can be browsed and edited in the local address book. The project does not bundle a PST parser or writer; the upstream `libpff` reader is alpha and is not integrated or validated here. Export Outlook mail to MBOX/EML for import. Do not treat a SQLite backup, MBOX, EML, PST, and `.cma` as interchangeable. OST remains out of scope.
- **Privacy information**: Settings includes a privacy-policy draft based on the source currently in this repository. It is marked for release review; the app database is not encrypted by the application, while account secrets are stored separately in Windows Credential Manager.

## Authentication Notes

- **Google / Gmail integration** is temporarily disabled. New connections, Google OAuth, Google account sync, and Google Contacts/Calendar API requests are blocked. Existing local mail is preserved, but previously configured Google accounts cannot reconnect or synchronize in this release. See the [Google integration restore guide](archive/google_integration/RESTORE_GUIDE.md).
- **Microsoft 365 / Outlook.com OAuth 2.0**:
  - Uses public-client PKCE (`S256`) and strictly omits `client_secret`.
- **Generic IMAP / POP3 and other providers**:
  - Stores standard password authentication (`password`) distinct from OAuth and App Passwords.
  - Supports custom host/port settings and server autodiscovery. Discovery only supplies candidate settings; it does not verify account access or guarantee provider compatibility.
  - IMAP uses implicit TLS on port 993 and STARTTLS on port 143. Remote custom IMAP endpoints with TLS disabled in settings also negotiate STARTTLS; port 993 cannot be selected without TLS.
  - SMTP uses implicit TLS on port 465 and supports STARTTLS on ports 25, 587, and 2525. Remote custom SMTP endpoints with TLS disabled also negotiate STARTTLS. TLS uses normal system certificate validation; invalid or untrusted certificates are not bypassed. For IMAP/SMTP, plaintext is reserved for loopback endpoints in the OS ephemeral-port range; configured local service ports (including Proton Mail Bridge defaults) use TLS/STARTTLS instead.
  - Standard username/password authentication uses the account email address as the login name. A separate login-name field is not currently available.

- **Provider compatibility**: Yahoo and iCloud are configured for provider app passwords; Zoho, Fastmail, AOL, GMX, WEB.DE, Yandex, Mail.com, Proton Mail Bridge, and custom domains depend on manually entered or autodiscovered server settings and the provider's current authentication policy. Proton Mail Bridge must be running locally and its TLS certificate must be trusted by Windows. Server presets and discovery are not evidence of a live provider connection. Real provider credentials and live account testing are not part of this source-level validation.

- **Apple iCloud Mail**:
  - Uses the preset IMAP server `imap.mail.me.com:993` and SMTP server `smtp.mail.me.com:587`. This client uses an app-specific password and does not implement Apple's browser authorization for supported third-party apps. Never enter the primary Apple Account password. See [Apple's iCloud Mail server settings](https://support.apple.com/en-ie/102525) and [app-specific password instructions](https://support.apple.com/en-us/102654).

## Building and Running

1. Build the Rust native engine (`celestial_mail_engine.dll`):
   ```powershell
   cargo build --manifest-path "rust\Cargo.toml"
   cargo build --release --manifest-path "rust\Cargo.toml"
   ```
2. Run Rust integration tests:
   ```powershell
   cargo test --manifest-path "rust\Cargo.toml"
   ```
3. Run Flutter analysis, tests, and Windows build inside `celestial_mail/`:
   ```powershell
   flutter pub get
   dart analyze
   flutter test
   flutter build windows --debug
   ```
