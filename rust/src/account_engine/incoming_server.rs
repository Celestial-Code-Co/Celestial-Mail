//! Unified incoming mail server abstraction dispatching IMAP or POP3.
//!
//! Adapted from Thunderbird `nsIMsgIncomingServer` and
//! `protocol_shared/src/authentication/authentication_provider.rs` (MPL-2.0).

use crate::account_engine::account_config::{IncomingProtocol, IncomingServerConfig};
use crate::account_engine::{imap, pop3, tls};

pub struct IncomingServer<'a> {
    config: &'a IncomingServerConfig,
}

impl<'a> IncomingServer<'a> {
    pub fn new(config: &'a IncomingServerConfig) -> Self {
        Self { config }
    }

    pub fn validate(&self) -> Result<(), String> {
        tls::validate_endpoint_security(
            &self.config.hostname,
            self.config.port,
            self.config.security,
            self.config.protocol.display_name(),
        )?;
        if self.config.username.trim().is_empty() {
            return Err(format!(
                "{} username is required.",
                self.config.protocol.display_name()
            ));
        }
        Ok(())
    }

    pub async fn test_connection(&self, secret: &str, use_oauth2: bool) -> Result<(), String> {
        self.validate()?;
        match self.config.protocol {
            IncomingProtocol::Imap => imap::test_connection(self.config, secret, use_oauth2).await,
            IncomingProtocol::Pop3 => pop3::test_connection(self.config, secret, use_oauth2).await,
        }
    }
}
