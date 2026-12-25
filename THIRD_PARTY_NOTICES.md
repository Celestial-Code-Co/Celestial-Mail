# Third-Party Notices & Open-Source Attribution

## Mozilla Thunderbird (`releases-comm-central`)

- **Source repository**: https://github.com/mozilla/releases-comm-central
- **License**: Mozilla Public License, v. 2.0 (MPL-2.0) — https://www.mozilla.org/MPL/2.0/
- **How used**: Celestial Mail does **not** embed Gecko, XPCOM, or the Thunderbird application binary. Selected engineering patterns and protocol/configuration architecture were studied from the supplied `rust/` subtree (`protocol_shared`, `mailnews_ui_glue`, `ews_xpcom/src/client/check_connectivity.rs`) and Thunderbird's public `config-v1.1.xml` Autoconfig / ISPDB specification, then rewritten cleanly in native Rust under `rust/src/account_engine/`.
- **Components referenced**:
  - `protocol_shared/src/authentication/authentication_provider.rs` — provider-neutral authentication abstraction with optional per-domain OAuth2 capability.
  - `protocol_shared/src/authentication/auth_cache_manager.rs` — credential-redacted `Debug` formatting and scoped server identity handling.
  - `protocol_shared/src/outgoing.rs` — required vs optional outgoing server configuration validation.
  - `protocol_shared/src/operation_sender/pref_based_server.rs` — structured incoming/outgoing server property modeling.
  - `protocol_shared/src/error.rs` — structured transport/authentication error categorization.
  - `mailnews_ui_glue/src/authentication_alerts.rs` — retry/abort outcome classification for auth errors.
  - `mailnews_ui_glue/src/connection_alerts.rs` — user-facing connection error mapping and success confirmation.
  - `mailnews_ui_glue/src/transport_sec_alerts.rs` — explicit transport security and certificate failure reporting.
  - `ews_xpcom/src/client/check_connectivity.rs` — minimal non-destructive connectivity verification pattern.

All Celestial Mail `rust/src/account_engine/` modules preserve MPL-2.0 header notices where concepts or specifications were adapted.
