use lettre::message::{header::ContentType, Attachment, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde::{Deserialize, Serialize};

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

impl CelestialSmtpClient {
    fn build_transport(
        config: &SmtpSessionConfig,
    ) -> Result<AsyncSmtpTransport<Tokio1Executor>, String> {
        let creds = Credentials::new(config.username.clone(), config.password.clone());
        let auth_mechs = if config.use_oauth2 {
            vec![Mechanism::Xoauth2]
        } else {
            vec![Mechanism::Plain, Mechanism::Login]
        };

        // Port 465 or explicit SSL on non-STARTTLS ports uses implicit TLS (`relay`).
        // Port 587 (or explicit STARTTLS port 2525) upgrades via STARTTLS (`starttls_relay`).
        // Plain TCP without TLS is only allowed when `ssl = false` on non-standard ports (e.g. loopback tests).
        if config.port == 465 || (config.ssl && config.port != 587 && config.port != 2525) {
            Ok(AsyncSmtpTransport::<Tokio1Executor>::relay(&config.host)
                .map_err(|e| format!("SMTP relay configuration failed: {}", e))?
                .port(config.port)
                .credentials(creds)
                .authentication(auth_mechs)
                .timeout(Some(std::time::Duration::from_secs(20)))
                .build())
        } else if config.port == 587 || config.port == 2525 || config.ssl {
            Ok(
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&config.host)
                    .map_err(|e| format!("SMTP STARTTLS configuration failed: {}", e))?
                    .port(config.port)
                    .credentials(creds)
                    .authentication(auth_mechs)
                    .timeout(Some(std::time::Duration::from_secs(20)))
                    .build(),
            )
        } else {
            let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&config.host)
                .port(config.port)
                .timeout(Some(std::time::Duration::from_secs(20)));
            if !config.password.is_empty() || config.use_oauth2 {
                builder = builder.credentials(creds).authentication(auth_mechs);
            }
            Ok(builder.build())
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
