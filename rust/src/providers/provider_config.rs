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

impl ProviderRegistry {
    pub fn get_preset_for_email(email: &str) -> Option<ProviderPreset> {
        let domain = email.split('@').nth(1)?.to_lowercase();

        if domain == "gmail.com" || domain == "googlemail.com" {
            Some(ProviderPreset {
                name: "Google / Gmail",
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
