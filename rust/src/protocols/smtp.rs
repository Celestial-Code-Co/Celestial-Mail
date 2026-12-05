use lettre::message::{header::ContentType, Attachment, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde::{Deserialize, Serialize};

use crate::protocols::{is_loopback_test_endpoint, validate_endpoint};

pub struct SmtpSessionConfig {
    pub host: String,
    pub port: u16,
    pub ssl: bool,
    pub username: String,
    pub password: String,
    pub use_oauth2: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxAttachment {
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendEmailRequest {
    pub from_name: String,
    pub from_address: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub body_text: String,
    pub body_html: Option<String>,
    pub attachments: Vec<OutboxAttachment>,
}

pub struct CelestialSmtpClient;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SmtpSecurityMode {
    ImplicitTls,
    StartTls,
    Plaintext,
}

impl CelestialSmtpClient {
    fn security_mode(config: &SmtpSessionConfig) -> SmtpSecurityMode {
        if config.port == 465 || (config.ssl && config.port != 587 && config.port != 2525) {
            SmtpSecurityMode::ImplicitTls
        } else if matches!(config.port, 25 | 587 | 2525)
            || !is_loopback_test_endpoint(&config.host, config.port)
        {
            SmtpSecurityMode::StartTls
        } else {
            SmtpSecurityMode::Plaintext
        }
    }

    fn build_transport(
        config: &SmtpSessionConfig,
    ) -> Result<AsyncSmtpTransport<Tokio1Executor>, String> {
        validate_endpoint(&config.host, config.port, "SMTP")?;
        if config.username.trim().is_empty() {
            return Err("SMTP username is required".to_string());
        }

        let creds = Credentials::new(config.username.clone(), config.password.clone());
        let auth_mechs = if config.use_oauth2 {
            vec![Mechanism::Xoauth2]
        } else {
            vec![Mechanism::Plain, Mechanism::Login]
        };

        match Self::security_mode(config) {
            SmtpSecurityMode::ImplicitTls => {
                Ok(AsyncSmtpTransport::<Tokio1Executor>::relay(&config.host)
                    .map_err(|e| format!("SMTP TLS configuration failed: {}", e))?
                    .port(config.port)
                    .credentials(creds)
                    .authentication(auth_mechs)
                    .timeout(Some(std::time::Duration::from_secs(20)))
                    .build())
            }
            SmtpSecurityMode::StartTls => Ok(AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(
                &config.host,
            )
            .map_err(|e| format!("SMTP STARTTLS configuration failed: {}", e))?
            .port(config.port)
            .credentials(creds)
            .authentication(auth_mechs)
            .timeout(Some(std::time::Duration::from_secs(20)))
            .build()),
            SmtpSecurityMode::Plaintext => {
                let mut builder =
                    AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&config.host)
                        .port(config.port)
                        .timeout(Some(std::time::Duration::from_secs(20)));
                if !config.password.is_empty() || config.use_oauth2 {
                    builder = builder.credentials(creds).authentication(auth_mechs);
                }
                Ok(builder.build())
            }
        }
    }

    /// Validates SMTP TLS handshake, server certificates, and authentication credentials
    pub async fn test_connection(config: &SmtpSessionConfig) -> Result<(), String> {
        let transport = Self::build_transport(config)?;

        let ok = transport
            .test_connection()
            .await
            .map_err(|e| format!("SMTP connection test failed: {}", e))?;

        if !ok {
            return Err("SMTP server rejected connection test".to_string());
        }

        Ok(())
    }

    /// Sends an email message asynchronously over SMTP with TLS encryption
    pub async fn send_email(
        config: &SmtpSessionConfig,
        req: &SendEmailRequest,
    ) -> Result<String, String> {
        let from_str = if req.from_name.trim().is_empty() {
            req.from_address.clone()
        } else {
            format!(
                "\"{}\" <{}>",
                req.from_name.replace('"', ""),
                req.from_address
            )
        };

        let from_mailbox = from_str
            .parse()
            .map_err(|e| format!("Invalid FROM address: {}", e))?;

        let mut builder = Message::builder().from(from_mailbox).subject(&req.subject);

        for recipient in &req.to {
            let m = recipient
                .parse()
                .map_err(|e| format!("Invalid TO recipient {}: {}", recipient, e))?;
            builder = builder.to(m);
        }

        for recipient in &req.cc {
            let m = recipient
                .parse()
                .map_err(|e| format!("Invalid CC recipient {}: {}", recipient, e))?;
            builder = builder.cc(m);
        }

        for recipient in &req.bcc {
            let m = recipient
                .parse()
                .map_err(|e| format!("Invalid BCC recipient {}: {}", recipient, e))?;
            builder = builder.bcc(m);
        }

        let email_message = if req.attachments.is_empty() {
            if let Some(ref html) = req.body_html {
                let part = MultiPart::alternative()
                    .singlepart(SinglePart::plain(req.body_text.clone()))
                    .singlepart(SinglePart::html(html.clone()));
                builder
                    .multipart(part)
                    .map_err(|e| format!("Failed to build multipart body: {}", e))?
            } else {
                builder
                    .singlepart(SinglePart::plain(req.body_text.clone()))
                    .map_err(|e| format!("Failed to build plain text body: {}", e))?
            }
        } else {
            let body_part = if let Some(ref html) = req.body_html {
                MultiPart::alternative()
                    .singlepart(SinglePart::plain(req.body_text.clone()))
                    .singlepart(SinglePart::html(html.clone()))
            } else {
                MultiPart::alternative().singlepart(SinglePart::plain(req.body_text.clone()))
            };

            let mut multipart_mixed = MultiPart::mixed().multipart(body_part);

            for att in &req.attachments {
                let ct = ContentType::parse(&att.content_type)
                    .unwrap_or_else(|_| ContentType::parse("application/octet-stream").unwrap());
                let attachment = Attachment::new(att.filename.clone()).body(att.data.clone(), ct);
                multipart_mixed = multipart_mixed.singlepart(attachment);
            }

            builder
                .multipart(multipart_mixed)
                .map_err(|e| format!("Failed to build mixed body: {}", e))?
        };

        let transport = Self::build_transport(config)?;

        let response = transport
            .send(email_message)
            .await
            .map_err(|e| format!("Failed to send email via SMTP: {}", e))?;

        Ok(format!("Sent successfully: {:?}", response))
    }
}

#[cfg(test)]
mod tests {
    use super::{CelestialSmtpClient, SmtpSecurityMode, SmtpSessionConfig};

    fn config(host: &str, port: u16, ssl: bool) -> SmtpSessionConfig {
        SmtpSessionConfig {
            host: host.to_string(),
            port,
            ssl,
            username: "user@example.test".to_string(),
            password: "password".to_string(),
            use_oauth2: false,
        }
    }

    #[test]
    fn standard_and_custom_remote_smtp_use_tls() {
        assert_eq!(
            CelestialSmtpClient::security_mode(&config("smtp.example.test", 465, false)),
            SmtpSecurityMode::ImplicitTls
        );
        assert_eq!(
            CelestialSmtpClient::security_mode(&config("smtp.example.test", 587, false)),
            SmtpSecurityMode::StartTls
        );
        assert_eq!(
            CelestialSmtpClient::security_mode(&config("smtp.example.test", 25, false)),
            SmtpSecurityMode::StartTls
        );
        assert_eq!(
            CelestialSmtpClient::security_mode(&config("smtp.example.test", 8465, false)),
            SmtpSecurityMode::StartTls
        );
    }

    #[test]
    fn plaintext_smtp_remains_available_for_loopback_test_servers() {
        assert_eq!(
            CelestialSmtpClient::security_mode(&config("127.0.0.1", 50000, false)),
            SmtpSecurityMode::Plaintext
        );
        assert_eq!(
            CelestialSmtpClient::security_mode(&config("127.0.0.1", 1025, false)),
            SmtpSecurityMode::StartTls
        );
    }
}
