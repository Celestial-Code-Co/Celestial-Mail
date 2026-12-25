# Celestial Storage Technology (`.cst`) Format Specification

## Overview

`.cst` is Celestial Mail's native, versioned, authenticated-encrypted storage container format (currently Version 2, backward-compatible with Version 1 readers). It serves as the active operational encrypted persistence backend—combining emails, extended metadata, inline CID image references, deduplicated content-addressed attachment blobs, search index, outbox, sync state, rules, workflows, contacts, calendars, tasks, templates, signatures, and settings into an atomic, crash-recoverable `.cst` file.

## Binary Layout (Version 1 & Version 2)

| Offset | Size | Field | Description |
| --- | --- | --- | --- |
| `0` | `8` bytes | `Magic` | ASCII container magic `CST1\x00\x00\x00\x01` |
| `8` | `4` bytes | `FormatVersion` | Little-endian `u32` (`1` or `2`) |
| `12` | `4` bytes | `Flags` | Little-endian `u32` (`1` = ChaCha20-Poly1305 AEAD) |
| `16` | `16` bytes | `Salt` | Random 128-bit HKDF salt |
| `32` | `12` bytes | `Nonce` | Random 96-bit ChaCha20-Poly1305 nonce |
| `44` | `4` bytes | `HeaderLen` | Little-endian `u32` byte length of JSON header |
| `48` | `HeaderLen` bytes | `HeaderJSON` | UTF-8 JSON `CstHeader` (authenticated via AEAD AAD) |
| `48 + HeaderLen` | variable | `Ciphertext` | ChaCha20-Poly1305 encrypted UTF-8 JSON `CstStorePayload` |
| `EOF - 16` | `16` bytes | `AuthTag` | Poly1305 authentication tag over `AAD = bytes[0..48+HeaderLen]` and `Ciphertext` |

## Runtime Operational Architecture

- **Active Container Selection**: Each storage directory persists its active `.cst` container path in `Data/.cst_active_path` (defaulting to `Data/celestial_mail.cst`). Users can create new `.cst` containers, open existing `.cst` files, change active storage locations, and back up/restore verified `.cst` archives from Settings → Storage & Backup.
- **In-Memory Query & FTS5 Cache**: At runtime, the decrypted `.cst` container hydrates an in-memory SQLite + FTS5 index (`Connection::open_in_memory()`). Operational mutations commit atomically back to the active `.cst` container via serialized `commit_cst_now()` writes rather than maintaining an unencrypted operational `.db` file.
- **Crash & Interrupted-Write Recovery**: On startup or container open, stale `.*.cst.tmp-*` staging files are purged. If a crash interrupted the final swap leaving the primary `.cst` absent while a verified `*.cst.bak` exists, recovery validates `.cst.bak` and restores it cleanly. Existing `.cst` files that fail AEAD/SHA-256/blob integrity checks raise explicit corruption errors without silent overwrites.

## Key Management & Encryption Boundaries

- **Encryption at Rest (`.cst`)**:
  - A 256-bit master key is generated using the OS CSPRNG and persisted in Windows Credential Manager (DPAPI-protected) under target `celestial_mail.cst_master_key_v1`.
  - Per-file encryption keys are derived via `HKDF-SHA256(salt, master_key, "celestial-cst-v1-aead")`.
  - Payload integrity is protected both by the Poly1305 tag and a `payload_sha256` digest stored in the authenticated header.
- **Transport Encryption**: Handled independently via TLS 1.2+/STARTTLS with system certificate verification in IMAP, POP3, and SMTP.
- **End-to-End Encryption**: Planned separately for OpenPGP / S/MIME message bodies so local rest encryption and remote transport security remain cleanly decoupled.

## Atomic Writes, Deduplication, and Migration

1. **Deduplication**: Attachments and inline CID images are content-addressed by their SHA-256 hex digest in `blobs`. Duplicate files referenced across messages are stored once.
2. **Atomic Writes**: Payloads are written to `.<name>.cst.tmp-<uuid>`, flushed and `sync_all()`ed, decrypted and verified post-write, backed up (`*.cst.bak`) if replacing an existing `.cst`, and atomically renamed into place.
3. **Migration Guarantees**:
   - SQLite `PRAGMA integrity_check` is verified before reading.
   - An online SQLite backup is created in `Backups/pre-cst-migration-<timestamp>.db` for rollback.
   - The resulting `.cst` container is decrypted and all blob SHA-256 digests are verified.
   - Source SQLite data and attachment files are **never deleted** by migration.
