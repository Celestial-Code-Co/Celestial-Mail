pub struct ProviderPreset {
    pub name: &'static str,
    pub imap_host: &'static str,
    pub imap_port: u16,
    pub imap_ssl: bool,
    pub smtp_host: &'static str,
    pub smtp_port: u16,
    pub smtp_ssl: bool,
}

pub struct ProviderRegistry;

pub const GOOGLE_INTEGRATION_DISABLED_ERROR: &str =
    "Google OAuth 2.0 integration is disabled in this release. Connect Gmail via IMAP/POP3 using an App Password.";

impl ProviderRegistry {
    pub fn is_google_email(email: &str) -> bool {
        email.rsplit_once('@').map_or(false, |(_, domain)| {
            domain.eq_ignore_ascii_case("gmail.com")
                || domain.eq_ignore_ascii_case("googlemail.com")
        })
    }

    pub fn is_google_provider(provider_type: &str) -> bool {
        let provider = provider_type.trim().to_ascii_lowercase();
        provider.contains("google") || provider.contains("gmail")
    }

    /// Blocks Google OAuth 2.0 while allowing manual Gmail IMAP/POP3/SMTP with App Password or password.
    pub fn is_google_mail_auth_disabled(
        email: &str,
        provider_type: &str,
        auth_mode: &str,
    ) -> bool {
        auth_mode.eq_ignore_ascii_case("oauth2")
            && (Self::is_google_provider(provider_type) || Self::is_google_email(email))
    }

    pub fn is_google_account(email: &str, provider_type: &str) -> bool {
        Self::is_google_provider(provider_type) || Self::is_google_email(email)
    }

    pub fn get_preset_for_email(email: &str) -> Option<ProviderPreset> {
        let domain = email.split('@').nth(1)?.to_lowercase();

        if domain == "gmail.com" || domain == "googlemail.com" {
            Some(ProviderPreset {
                name: "Gmail",
                imap_host: "imap.gmail.com",
                imap_port: 993,
                imap_ssl: true,
                smtp_host: "smtp.gmail.com",
                smtp_port: 465,
                smtp_ssl: true,
            })
        } else if domain == "outlook.com"
            || domain == "hotmail.com"
            || domain == "live.com"
            || domain == "office365.com"
        {
            Some(ProviderPreset {
                name: "Microsoft 365 / Outlook",
                imap_host: "outlook.office365.com",
                imap_port: 993,
                imap_ssl: true,
                smtp_host: "smtp.office365.com",
                smtp_port: 587,
                smtp_ssl: false, // STARTTLS
            })
        } else if domain == "icloud.com" || domain == "me.com" || domain == "mac.com" {
            Some(ProviderPreset {
                name: "Apple iCloud",
                imap_host: "imap.mail.me.com",
                imap_port: 993,
                imap_ssl: true,
                smtp_host: "smtp.mail.me.com",
                smtp_port: 587,
                smtp_ssl: false,
            })
        } else if domain == "fastmail.com" {
            Some(ProviderPreset {
                name: "Fastmail",
                imap_host: "imap.fastmail.com",
                imap_port: 993,
                imap_ssl: true,
                smtp_host: "smtp.fastmail.com",
                smtp_port: 465,
                smtp_ssl: true,
            })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ProviderRegistry;

    #[test]
    fn google_accounts_are_identified_without_removing_other_provider_presets() {
        assert!(ProviderRegistry::is_google_account(
            "user@gmail.com",
            "genericImap"
        ));
        assert!(ProviderRegistry::is_google_account(
            "user@googlemail.com",
            "custom"
        ));
        assert!(ProviderRegistry::is_google_account(
            "user@example.org",
            "Google / Gmail"
        ));
        let gmail_preset = ProviderRegistry::get_preset_for_email("user@gmail.com")
            .expect("Gmail preset should be available");
        assert_eq!(gmail_preset.imap_host, "imap.gmail.com");
        assert_eq!(gmail_preset.imap_port, 993);
        assert!(gmail_preset.imap_ssl);
        assert_eq!(gmail_preset.smtp_host, "smtp.gmail.com");
        assert_eq!(gmail_preset.smtp_port, 465);
        assert!(gmail_preset.smtp_ssl);
        assert!(ProviderRegistry::get_preset_for_email("user@googlemail.com").is_some());
        assert!(ProviderRegistry::get_preset_for_email("user@outlook.com").is_some());
        assert!(ProviderRegistry::get_preset_for_email("user@icloud.com").is_some());
    }

    #[test]
    fn manual_gmail_protocols_work_while_google_oauth_remains_disabled() {
        assert!(!ProviderRegistry::is_google_mail_auth_disabled(
            "user@gmail.com",
            "genericImap",
            "app_password"
        ));
        assert!(!ProviderRegistry::is_google_mail_auth_disabled(
            "user@googlemail.com",
            "generic_pop3",
            "password"
        ));
        assert!(!ProviderRegistry::is_google_mail_auth_disabled(
            "user@gmail.com",
            "gmail",
            "app_password"
        ));
        assert!(!ProviderRegistry::is_google_mail_auth_disabled(
            "user@gmail.com",
            "gmail",
            "password"
        ));
        assert!(ProviderRegistry::is_google_mail_auth_disabled(
            "user@gmail.com",
            "genericImap",
            "oauth2"
        ));
        assert!(ProviderRegistry::is_google_mail_auth_disabled(
            "user@gmail.com",
            "gmail",
            "oauth2"
        ));
        assert!(ProviderRegistry::is_google_mail_auth_disabled(
            "user@example.org",
            "Google / Gmail",
            "oauth2"
        ));
    }
}
