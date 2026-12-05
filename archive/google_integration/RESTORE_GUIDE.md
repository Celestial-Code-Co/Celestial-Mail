# Google Integration Restore Guide

Google/Gmail support is archived and inactive in the current release. The source snapshots under `original/` are reference copies, not an immediately buildable feature branch. Do not copy entire files back over active files: many contain shared Microsoft, iCloud, and generic-provider behavior that has continued to evolve.

## Preserved Features

The archive preserves the previous implementation of:

- Google browser OAuth 2.0 Authorization Code with PKCE and loopback callback.
- Gmail IMAP/SMTP authentication through XOAUTH2 in the Rust mail engine.
- Google People API contact synchronization and contact create/update/delete.
- Google Calendar API incremental synchronization and event create/update/delete.
- Account onboarding, settings UI, Google account model labels, sample data, and related tests.
- Rust account/provider routing, OAuth refresh behavior, and FFI connection paths.

Google mail synchronization used IMAP/SMTP; it did not use the Gmail REST API for ordinary message synchronization.

## Preserved Source Locations

All paths below are relative to this directory:

- Flutter OAuth: `original/celestial_mail/lib/core/auth/oauth_service.dart`
- Flutter account model and onboarding: `original/celestial_mail/lib/core/models/email_account.dart`, `original/celestial_mail/lib/features/accounts/add_account_dialog.dart`
- Flutter settings and provider UI: `original/celestial_mail/lib/features/settings/settings_view.dart`, `original/celestial_mail/lib/features/contacts/contacts_view.dart`, `original/celestial_mail/lib/core/sample_data/sample_mail_data.dart`
- Google People API: `original/celestial_mail/lib/core/contacts/contacts_sync_service.dart`
- Google Calendar API: `original/celestial_mail/lib/core/calendar/calendar_sync_service.dart`
- Flutter tests: `original/celestial_mail/test/contacts_sync_test.dart`, `original/celestial_mail/test/ffi_e2e_test.dart`, `original/celestial_mail/test/oauth_and_persistence_test.dart`, `original/celestial_mail/test/sync_monitor_test.dart`, `original/celestial_mail/test/widget_test.dart`
- Rust OAuth and provider flow: `original/rust/src/authentication/oauth.rs`, `original/rust/src/providers/provider_config.rs`, `original/rust/src/synchronization/engine.rs`, `original/rust/src/api/bridge.rs`, `original/rust/src/api/ffi.rs`
- Rust test: `original/rust/tests/engine_test.rs`
- Previous setup notes: `original/README.md`

The application still has shared provider, account-persistence, and protocol code outside this archive. Review the current files and their tests before reintroducing archived sections.

## Dependencies and Versions

There were no Google-only package dependencies in the active Flutter or Rust manifests. The relevant shared Flutter dependencies in `celestial_mail/pubspec.yaml` are:

- `http: ^1.2.2` — shared HTTP client used by provider REST integrations.
- `url_launcher: ^6.3.1` — shared browser-launch support.
- `ffi: ^2.1.2` — shared native interop support.

These are not Google-only and must not be removed for this feature. Other shared packages include `flutter_riverpod: ^3.5.0`; there is no `googleapis` or Google authentication package to restore. The Rust implementation uses existing shared dependencies from `rust/Cargo.toml` (notably `tokio: 1`, `native-tls: 0.2`, `tokio-native-tls: 0.3`, `serde: 1.0`, and `flutter_rust_bridge = 2.11.1`). Recheck manifests and lockfiles at restoration time; the constraints above describe the current project configuration, not a guarantee of upstream compatibility.

## Google Cloud Configuration

Before enabling the feature again:

1. Select or create a Google Cloud project and configure the OAuth consent screen and audience.
2. Register a Desktop application OAuth client. Provide its public client ID through the supported build configuration or app settings; do not commit a client secret or credential.
3. Configure the requested Google APIs for features being restored. Gmail IMAP/SMTP uses OAuth against the Gmail IMAP/SMTP servers; People API is required for contact synchronization and Calendar API for calendar synchronization.
4. Configure test users while the consent screen is in Testing. Review Google's current verification and restricted-scope requirements before release.
5. Test the loopback redirect flow on each supported desktop platform. The archived flow binds `127.0.0.1` to an ephemeral port and uses `/oauth/callback/`.

The archived source included a public OAuth client ID. It is not a secret, but it may be invalid or unsuitable for a restored release; configure and validate a client owned by the project.

## OAuth Flow and Previously Used Scopes

The archived Flutter `OAuthService` generated a PKCE verifier/challenge (`S256`), state value, and loopback redirect URI, opened the system browser, validated the callback state, and exchanged the authorization code. It requested offline access using `access_type=offline` and `prompt=consent`. OAuth credentials were serialized for the native account credential path; the Rust engine handled token refresh and XOAUTH2 protocol authentication.

Scopes identifiable in the archived implementation:

- Default Gmail IMAP/SMTP: `openid`, `email`, `profile`, and `https://mail.google.com/`.
- Optional Gmail REST mail capabilities: `https://www.googleapis.com/auth/gmail.readonly`, `https://www.googleapis.com/auth/gmail.modify`, and `https://www.googleapis.com/auth/gmail.send`.
- People API contacts: `https://www.googleapis.com/auth/contacts`.

**Calendar scope gap:** the archived calendar service called Google Calendar API endpoints, but the archived OAuth scope builder did not request a Calendar scope. Before restoring Calendar sync, select and request the appropriate current Calendar API scope (prefer least privilege), obtain consent, and test authorization. Do not assume the old token was sufficient.

## Integration Points

- `ProviderType.gmail` and account identity determine provider behavior; legacy account decoding and persisted data must remain compatible.
- `OAuthService` configures authorization and credentials.
- The Rust FFI and synchronization engine create/test accounts and route IMAP/SMTP OAuth credentials.
- `ContactsSyncService` and `CalendarSyncService` use saved account credentials for Google REST API calls.
- Account onboarding and settings expose connection/configuration actions.

## Files Changed to Deactivate Google

The active implementation was changed in:

- `README.md`
- Flutter: `celestial_mail/lib/core/auth/oauth_service.dart`, `celestial_mail/lib/core/auth/server_autodiscovery.dart`, `celestial_mail/lib/core/models/email_account.dart`, `celestial_mail/lib/core/contacts/contacts_sync_service.dart`, `celestial_mail/lib/core/calendar/calendar_sync_service.dart`, `celestial_mail/lib/core/sample_data/sample_mail_data.dart`, `celestial_mail/lib/features/accounts/add_account_dialog.dart`, `celestial_mail/lib/features/contacts/contacts_view.dart`, and `celestial_mail/lib/features/settings/settings_view.dart`
- Rust: `rust/src/api/bridge.rs`, `rust/src/api/ffi.rs`, `rust/src/authentication/oauth.rs`, `rust/src/providers/provider_config.rs`, and `rust/src/synchronization/engine.rs`
- Tests were updated to assert disabled Google behavior and retain shared-provider coverage.

Google-specific dependencies were not removed because no Google-only packages existed; the overlapping HTTP, OAuth-launch, FFI, and Rust dependencies are still required by other integrations.

## Restoration Steps

1. Create a separate feature branch and compare each archived source with its current counterpart.
2. Restore the Google OAuth descriptor, scopes, account onboarding/settings controls, and provider-specific logic selectively. Keep shared Microsoft, iCloud, Yahoo, and generic-provider changes intact.
3. Restore Rust connection, token refresh, IMAP/SMTP, and FFI paths in the current architecture. Preserve legacy account/database decoding.
4. Configure a valid project-owned OAuth client without embedding secrets. Re-evaluate consent, scopes, token persistence, and callback handling.
5. Add back Google Contacts/Calendar paths only after API scopes and data synchronization behavior are reviewed. Resolve the Calendar scope gap above.
6. Restore and update tests from `original/celestial_mail/test/` and `original/rust/tests/`; add tests proving other providers remain unaffected.
7. Verify that disabled code is no longer reachable through UI, direct service calls, FFI entry points, account reconnect, sync, contacts, calendar, and autodiscovery.
8. Run Flutter analysis/tests, Rust tests, Windows and Web builds, and live OAuth/API testing using a dedicated test account.

## Compatibility and Migration Work

- The archived source predates the current disabled-path guards and may not match the current shared-provider architecture.
- Google OAuth client IDs, consent screen state, API enablement, and scope verification can change; the archived public client ID should not be assumed usable.
- The calendar implementation may fail authorization until a Calendar scope is added and consent is renewed.
- Google scopes are sensitive/restricted and may require verification. Review data-handling and privacy disclosures before release.
- Existing Google account records and locally stored mail are retained for compatibility, but active network connection and sync are intentionally disabled. Test reactivation against existing records and credential storage without logging or exporting tokens.
- Desktop loopback OAuth and FFI assumptions may not work on Web or other targets without separate implementation.
