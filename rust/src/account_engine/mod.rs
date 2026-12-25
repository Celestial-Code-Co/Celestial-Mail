//! Native Rust account engine adapted from Mozilla Thunderbird's
//! `releases-comm-central` architecture (MPL-2.0 reference).
//!
//! Reference crates studied from the supplied Thunderbird archive (`rust.zip`):
//! - `protocol_shared/src/authentication/` (provider-neutral auth & redacted debug cache)
//! - `protocol_shared/src/outgoing.rs` (required/optional outgoing server properties)
//! - `protocol_shared/src/operation_sender/pref_based_server.rs` (server config keys)
//! - `protocol_shared/src/error.rs` (structured protocol errors)
//! - `mailnews_ui_glue/src/{authentication_alerts,connection_alerts,transport_sec_alerts}.rs`
//! - `ews_xpcom/src/client/check_connectivity.rs` (minimal connectivity verification)
//!
//! This Source Code Form is subject to the terms of the Mozilla Public
//! License, v. 2.0. If a copy of the MPL was not distributed with this
//! file, You can obtain one at http://mozilla.org/MPL/2.0/.

pub mod account_config;
pub mod account_identity;
pub mod account_manager;
pub mod account_persistence;
pub mod authentication;
pub mod autoconfig;
pub mod connection_validator;
pub mod imap;
pub mod incoming_server;
pub mod pop3;
pub mod server_discovery;
pub mod smtp;
pub mod tls;

pub use account_config::{
    AccountConfig, AuthMethod, ConfigConfidence, ConfigSource, IncomingProtocol,
    IncomingServerConfig, OAuth2Config, OutgoingServerConfig, SocketSecurity,
};
pub use account_identity::AccountIdentity;
pub use account_manager::AccountManager;
pub use autoconfig::{AutoconfigDocument, AutoconfigServerOption};
pub use connection_validator::{ConnectionTestReport, ConnectionValidator, SideValidationReport};
pub use server_discovery::{DiscoveryReport, DiscoveryStep, ServerDiscovery};
