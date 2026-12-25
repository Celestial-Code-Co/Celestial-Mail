pub struct ProviderPreset {
    pub name: &'static str,
    pub imap_host: &'static str,
    pub imap_port: u16,
    pub imap_ssl: bool,
    pub pop3_host: &'static str,
    pub pop3_port: u16,
    pub pop3_ssl: bool,
    pub smtp_host: &'static str,
    pub smtp_port: u16,
    pub smtp_ssl: bool,
    pub notes: Option<&'static str>,
}

pub struct ProviderRegistry;

fn host_matches_suffix(host: &str, suffix: &str) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let s = suffix.trim().trim_start_matches('.').to_ascii_lowercase();
    h == s || h.ends_with(&format!(".{s}"))
}

fn is_google_workspace_mx(host: &str) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() {
        return false;
    }
    h == "imap.gmail.com"
        || h == "pop.gmail.com"
        || h == "smtp.gmail.com"
        || h == "smtp-relay.gmail.com"
        || h == "smtp.google.com"
        || host_matches_suffix(&h, "l.google.com")
        || host_matches_suffix(&h, "googlemail.com")
        || (host_matches_suffix(&h, "google.com") && h.contains("aspmx"))
}

impl ProviderRegistry {
    /// Identifies the hosted provider from a DNS MX target hostname.
    /// MX hostnames are used solely to recognize the hosting platform—never copied
    /// verbatim as IMAP/SMTP endpoints.
    pub fn detect_provider_from_mx(mx_host: &str) -> Option<ProviderPreset> {
        let mx = mx_host.trim().trim_end_matches('.').to_ascii_lowercase();
        if mx.is_empty() {
            return None;
        }

        if is_google_workspace_mx(&mx) {
            return Some(ProviderPreset {
                name: "Google Workspace",
                imap_host: "imap.gmail.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.gmail.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.gmail.com",
                smtp_port: 465,
                smtp_ssl: true,
                notes: Some("Use a 16-character App Password or configure optional custom OAuth2 in Advanced settings."),
            });
        }

        if host_matches_suffix(&mx, "mail.protection.outlook.com")
            || host_matches_suffix(&mx, "olc.protection.outlook.com")
            || host_matches_suffix(&mx, "mx.microsoft")
        {
            return Some(ProviderPreset {
                name: "Microsoft 365",
                imap_host: "outlook.office365.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "outlook.office365.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.office365.com",
                smtp_port: 587,
                smtp_ssl: false,
                notes: Some(
                    "Verify IMAP/SMTP AUTH is enabled by your Microsoft 365 administrator.",
                ),
            });
        }

        if host_matches_suffix(&mx, "zoho.in") {
            return Some(ProviderPreset {
                name: "Zoho Mail (India)",
                imap_host: "imappro.zoho.in",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "poppro.zoho.in",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtppro.zoho.in",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            });
        }
        if host_matches_suffix(&mx, "zoho.eu") {
            return Some(ProviderPreset {
                name: "Zoho Mail (EU)",
                imap_host: "imappro.zoho.eu",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "poppro.zoho.eu",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtppro.zoho.eu",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            });
        }
        if host_matches_suffix(&mx, "zoho.com.au") {
            return Some(ProviderPreset {
                name: "Zoho Mail (Australia)",
                imap_host: "imappro.zoho.com.au",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "poppro.zoho.com.au",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtppro.zoho.com.au",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            });
        }
        if host_matches_suffix(&mx, "zoho.jp") {
            return Some(ProviderPreset {
                name: "Zoho Mail (Japan)",
                imap_host: "imappro.zoho.jp",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "poppro.zoho.jp",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtppro.zoho.jp",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            });
        }
        if host_matches_suffix(&mx, "zoho.com") {
            return Some(ProviderPreset {
                name: "Zoho Mail",
                imap_host: "imappro.zoho.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "poppro.zoho.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtppro.zoho.com",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            });
        }

        if host_matches_suffix(&mx, "mail.icloud.com") {
            return Some(ProviderPreset {
                name: "Apple iCloud",
                imap_host: "imap.mail.me.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.mail.me.com",
                smtp_port: 587,
                smtp_ssl: false,
                notes: Some(
                    "iCloud Mail requires an app-specific password generated at account.apple.com.",
                ),
            });
        }

        if host_matches_suffix(&mx, "messagingengine.com") {
            return Some(ProviderPreset {
                name: "Fastmail",
                imap_host: "imap.fastmail.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.fastmail.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.fastmail.com",
                smtp_port: 465,
                smtp_ssl: true,
                notes: Some("Use a Fastmail app password with IMAP/SMTP access enabled."),
            });
        }

        if host_matches_suffix(&mx, "yahoodns.net") {
            return Some(ProviderPreset {
                name: "Yahoo Mail",
                imap_host: "imap.mail.yahoo.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.mail.yahoo.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.mail.yahoo.com",
                smtp_port: 465,
                smtp_ssl: true,
                notes: Some("Use a Yahoo app password for IMAP/POP3 and SMTP access."),
            });
        }

        if host_matches_suffix(&mx, "migadu.com") {
            return Some(ProviderPreset {
                name: "Migadu",
                imap_host: "imap.migadu.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.migadu.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.migadu.com",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            });
        }

        if host_matches_suffix(&mx, "emailsrvr.com") {
            return Some(ProviderPreset {
                name: "Rackspace Email",
                imap_host: "secure.emailsrvr.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "secure.emailsrvr.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "secure.emailsrvr.com",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            });
        }

        None
    }

    pub fn get_preset_for_email(email: &str) -> Option<ProviderPreset> {
        let domain = email.split('@').nth(1)?.trim().to_lowercase();

        if domain == "gmail.com" || domain == "googlemail.com" {
            Some(ProviderPreset {
                name: "Gmail",
                imap_host: "imap.gmail.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.gmail.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.gmail.com",
                smtp_port: 465,
                smtp_ssl: true,
                notes: Some("Use a 16-character App Password (2-Step Verification required) or configure custom OAuth2 in Advanced settings."),
            })
        } else if domain == "outlook.com"
            || domain == "hotmail.com"
            || domain == "live.com"
            || domain == "msn.com"
            || domain == "office365.com"
        {
            Some(ProviderPreset {
                name: "Microsoft 365 / Outlook",
                imap_host: "outlook.office365.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "outlook.office365.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.office365.com",
                smtp_port: 587,
                smtp_ssl: false,
                notes: Some("Ensure IMAP/SMTP access is enabled in your account settings."),
            })
        } else if domain == "icloud.com" || domain == "me.com" || domain == "mac.com" {
            Some(ProviderPreset {
                name: "Apple iCloud",
                imap_host: "imap.mail.me.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.mail.me.com",
                smtp_port: 587,
                smtp_ssl: false,
                notes: Some("Apple iCloud requires an app-specific password."),
            })
        } else if domain == "fastmail.com" || domain == "fastmail.fm" {
            Some(ProviderPreset {
                name: "Fastmail",
                imap_host: "imap.fastmail.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.fastmail.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.fastmail.com",
                smtp_port: 465,
                smtp_ssl: true,
                notes: Some("Use a Fastmail app password."),
            })
        } else if domain == "yahoo.com"
            || domain == "ymail.com"
            || domain == "rocketmail.com"
            || domain == "yahoo.co.uk"
            || domain == "yahoo.de"
            || domain == "yahoo.fr"
            || domain == "yahoo.in"
            || domain == "yahoo.co.in"
        {
            Some(ProviderPreset {
                name: "Yahoo Mail",
                imap_host: "imap.mail.yahoo.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.mail.yahoo.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.mail.yahoo.com",
                smtp_port: 465,
                smtp_ssl: true,
                notes: Some("Use a Yahoo app password."),
            })
        } else if domain == "aol.com" {
            Some(ProviderPreset {
                name: "AOL Mail",
                imap_host: "imap.aol.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.aol.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.aol.com",
                smtp_port: 465,
                smtp_ssl: true,
                notes: Some("Use an AOL app password."),
            })
        } else if domain == "zoho.com" || domain == "zohomail.com" {
            Some(ProviderPreset {
                name: "Zoho Mail",
                imap_host: "imap.zoho.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.zoho.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.zoho.com",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            })
        } else if domain == "zoho.in" {
            Some(ProviderPreset {
                name: "Zoho Mail (India)",
                imap_host: "imap.zoho.in",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.zoho.in",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.zoho.in",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            })
        } else if domain == "zoho.eu" {
            Some(ProviderPreset {
                name: "Zoho Mail (EU)",
                imap_host: "imap.zoho.eu",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.zoho.eu",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.zoho.eu",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            })
        } else if domain == "zoho.com.au" {
            Some(ProviderPreset {
                name: "Zoho Mail (Australia)",
                imap_host: "imap.zoho.com.au",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.zoho.com.au",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.zoho.com.au",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            })
        } else if domain == "zoho.jp" {
            Some(ProviderPreset {
                name: "Zoho Mail (Japan)",
                imap_host: "imap.zoho.jp",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.zoho.jp",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.zoho.jp",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            })
        } else if domain == "gmx.com" || domain == "gmx.net" || domain == "gmx.de" {
            Some(ProviderPreset {
                name: "GMX Mail",
                imap_host: "imap.gmx.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.gmx.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "mail.gmx.com",
                smtp_port: 587,
                smtp_ssl: false,
                notes: None,
            })
        } else if domain == "web.de" {
            Some(ProviderPreset {
                name: "WEB.DE",
                imap_host: "imap.web.de",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop3.web.de",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.web.de",
                smtp_port: 587,
                smtp_ssl: false,
                notes: None,
            })
        } else if domain == "yandex.com" || domain == "yandex.ru" || domain == "ya.ru" {
            Some(ProviderPreset {
                name: "Yandex Mail",
                imap_host: "imap.yandex.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.yandex.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.yandex.com",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            })
        } else if domain == "mail.com" {
            Some(ProviderPreset {
                name: "Mail.com",
                imap_host: "imap.mail.com",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop.mail.com",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.mail.com",
                smtp_port: 587,
                smtp_ssl: false,
                notes: None,
            })
        } else if domain == "posteo.de" || domain == "posteo.net" || domain == "posteo.org" {
            Some(ProviderPreset {
                name: "Posteo",
                imap_host: "posteo.de",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "posteo.de",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "posteo.de",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
            })
        } else if domain == "mailbox.org" {
            Some(ProviderPreset {
                name: "Mailbox.org",
                imap_host: "imap.mailbox.org",
                imap_port: 993,
                imap_ssl: true,
                pop3_host: "pop3.mailbox.org",
                pop3_port: 995,
                pop3_ssl: true,
                smtp_host: "smtp.mailbox.org",
                smtp_port: 465,
                smtp_ssl: true,
                notes: None,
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
    fn known_email_presets_resolve_accurately() {
        let gmail_preset = ProviderRegistry::get_preset_for_email("user@gmail.com")
            .expect("Gmail preset should be available");
        assert_eq!(gmail_preset.imap_host, "imap.gmail.com");
        assert_eq!(gmail_preset.imap_port, 993);
        assert!(gmail_preset.imap_ssl);
        assert_eq!(gmail_preset.pop3_host, "pop.gmail.com");
        assert_eq!(gmail_preset.pop3_port, 995);
        assert!(gmail_preset.pop3_ssl);
        assert_eq!(gmail_preset.smtp_host, "smtp.gmail.com");
        assert_eq!(gmail_preset.smtp_port, 465);
        assert!(gmail_preset.smtp_ssl);

        let posteo = ProviderRegistry::get_preset_for_email("user@posteo.de").unwrap();
        assert_eq!(posteo.imap_host, "posteo.de");
        assert_eq!(posteo.smtp_port, 465);
    }

    #[test]
    fn mx_detection_recognizes_hosted_platforms_without_using_mx_as_imap() {
        let gws = ProviderRegistry::detect_provider_from_mx("aspmx.l.google.com.")
            .expect("Google Workspace MX should match");
        assert_eq!(gws.name, "Google Workspace");
        assert_eq!(gws.imap_host, "imap.gmail.com");
        assert_eq!(gws.pop3_host, "pop.gmail.com");
        assert_eq!(gws.smtp_host, "smtp.gmail.com");

        let gws_smtp = ProviderRegistry::detect_provider_from_mx("smtp.google.com")
            .expect("Google Workspace single MX should match");
        assert_eq!(gws_smtp.imap_host, "imap.gmail.com");

        let m365 =
            ProviderRegistry::detect_provider_from_mx("company-com.mail.protection.outlook.com")
                .expect("M365 MX should match");
        assert_eq!(m365.imap_host, "outlook.office365.com");
        assert_eq!(m365.smtp_host, "smtp.office365.com");
        assert_eq!(m365.smtp_port, 587);
        assert!(!m365.smtp_ssl);

        let zoho_in = ProviderRegistry::detect_provider_from_mx("mx.zoho.in")
            .expect("Zoho IN MX should match");
        assert_eq!(zoho_in.imap_host, "imappro.zoho.in");
        assert_eq!(zoho_in.smtp_host, "smtppro.zoho.in");

        assert!(ProviderRegistry::detect_provider_from_mx("mail.customhost.example").is_none());
    }
}
