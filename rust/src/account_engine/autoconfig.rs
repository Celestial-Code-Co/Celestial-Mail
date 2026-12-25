//! Mozilla Thunderbird Autoconfig (`config-v1.1.xml`) & ISPDB XML parser.
//!
//! Supports:
//! - `<incomingServer type="imap|pop3">`
//! - `<outgoingServer type="smtp">`
//! - `<hostname>`, `<port>`, `<socketType>` (`SSL`, `STARTTLS`, `plain`)
//! - `<authentication>` (`password-cleartext`, `password-encrypted`, `OAuth2`, `none`)
//! - `<username>` placeholder expansion (`%EMAILADDRESS%`, `%EMAILLOCALPART%`, `%EMAILDOMAIN%`)
//! - `<displayName>` / `<displayShortName>`
//!
//! Reference: Mozilla Thunderbird Autoconfig XML specification (MPL-2.0).

use crate::account_engine::account_config::{
    expand_username_template, AuthMethod, IncomingProtocol, SocketSecurity,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoconfigServerOption {
    pub protocol: String, // "imap" | "pop3" | "smtp"
    pub hostname: String,
    pub port: u16,
    pub security: SocketSecurity,
    pub auth_method: AuthMethod,
    pub username: String,
    pub supports_oauth2: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoconfigDocument {
    pub provider_id: Option<String>,
    pub display_name: Option<String>,
    pub domains: Vec<String>,
    pub incoming_servers: Vec<AutoconfigServerOption>,
    pub outgoing_servers: Vec<AutoconfigServerOption>,
}

/// Candidate autoconfig URLs checked in priority order following Thunderbird's discovery flow.
pub fn candidate_autoconfig_urls(domain: &str) -> Vec<(String, &'static str)> {
    let d = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    vec![
        (
            format!("https://autoconfig.{d}/mail/config-v1.1.xml"),
            "domain_autoconfig",
        ),
        (
            format!("https://{d}/.well-known/autoconfig/mail/config-v1.1.xml"),
            "domain_autoconfig",
        ),
        (
            format!("https://autoconfig.thunderbird.net/v1.1/{d}"),
            "ispdb",
        ),
        (
            format!("http://autoconfig.{d}/mail/config-v1.1.xml"),
            "domain_autoconfig",
        ),
    ]
}

fn unescape_xml(raw: &str) -> String {
    raw.trim()
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn extract_tag_text(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let lower = block.to_ascii_lowercase();
    let open_lower = open.to_ascii_lowercase();
    let close_lower = close.to_ascii_lowercase();
    let start = lower.find(&open_lower)?;
    let after_open = &block[start + open.len()..];
    let gt = after_open.find('>')?;
    let content_start = start + open.len() + gt + 1;
    let rest_lower = &lower[content_start..];
    let end_rel = rest_lower.find(&close_lower)?;
    let text = unescape_xml(&block[content_start..content_start + end_rel]);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn extract_all_tag_texts(block: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let lower = block.to_ascii_lowercase();
    let open_lower = open.to_ascii_lowercase();
    let close_lower = close.to_ascii_lowercase();
    let mut results = Vec::new();
    let mut cursor = 0;

    while let Some(rel) = lower[cursor..].find(&open_lower) {
        let start = cursor + rel;
        let after_open_idx = start + open.len();
        let Some(next_ch) = block[after_open_idx..].chars().next() else {
            break;
        };
        if next_ch != '>' && !next_ch.is_whitespace() {
            cursor = after_open_idx;
            continue;
        }
        let Some(gt) = block[after_open_idx..].find('>') else {
            break;
        };
        let content_start = after_open_idx + gt + 1;
        let Some(end_rel) = lower[content_start..].find(&close_lower) else {
            break;
        };
        let value = unescape_xml(&block[content_start..content_start + end_rel]);
        if !value.is_empty() {
            results.push(value);
        }
        cursor = content_start + end_rel + close.len();
    }
    results
}

fn extract_blocks_with_attr(xml: &str, tag: &str) -> Vec<(String, String)> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let lower = xml.to_ascii_lowercase();
    let open_lower = open.to_ascii_lowercase();
    let close_lower = close.to_ascii_lowercase();
    let mut blocks = Vec::new();
    let mut cursor = 0;

    while let Some(rel) = lower[cursor..].find(&open_lower) {
        let start = cursor + rel;
        let after_open_idx = start + open.len();
        let Some(gt) = xml[after_open_idx..].find('>') else {
            break;
        };
        let attrs = xml[after_open_idx..after_open_idx + gt].to_string();
        let content_start = after_open_idx + gt + 1;
        let Some(end_rel) = lower[content_start..].find(&close_lower) else {
            break;
        };
        let inner = xml[content_start..content_start + end_rel].to_string();
        blocks.push((attrs, inner));
        cursor = content_start + end_rel + close.len();
    }
    blocks
}

fn extract_attr(attrs: &str, name: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let needle = format!("{name}=");
    let pos = lower.find(&needle.to_ascii_lowercase())?;
    let rest = attrs[pos + needle.len()..].trim_start();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let inner = &rest[1..];
    let end = inner.find(quote)?;
    Some(unescape_xml(&inner[..end]))
}

fn map_socket_type(raw: Option<&str>, protocol: &str, port: u16) -> SocketSecurity {
    match raw.unwrap_or("").trim().to_ascii_uppercase().as_str() {
        "SSL" => SocketSecurity::SslTls,
        "STARTTLS" => SocketSecurity::StartTls,
        "PLAIN" => {
            if protocol == "smtp" && matches!(port, 25 | 587 | 2525) {
                SocketSecurity::StartTls
            } else {
                SocketSecurity::NoneLocalOnly
            }
        }
        _ => match (protocol, port) {
            ("imap", 993) | ("pop3", 995) | ("smtp", 465) => SocketSecurity::SslTls,
            _ => SocketSecurity::StartTls,
        },
    }
}

fn map_auth_methods(methods: &[String]) -> (AuthMethod, bool) {
    let mut supports_oauth2 = false;
    let mut prefers_password = false;
    for raw in methods {
        match raw.trim().to_ascii_lowercase().as_str() {
            "oauth2" | "xoauth2" => supports_oauth2 = true,
            "password-cleartext" | "password-encrypted" | "plain" | "login" => {
                prefers_password = true;
            }
            _ => {}
        }
    }
    if prefers_password {
        (AuthMethod::PasswordCleartext, supports_oauth2)
    } else if supports_oauth2 {
        (AuthMethod::OAuth2, true)
    } else {
        (AuthMethod::PasswordCleartext, false)
    }
}

/// Parses a Thunderbird `config-v1.1.xml` document for `email`, expanding username templates.
pub fn parse_config_xml(xml: &str, email: &str) -> Result<AutoconfigDocument, String> {
    if !xml.to_ascii_lowercase().contains("<emailprovider") {
        return Err("Autoconfig XML does not contain an <emailProvider> element.".to_string());
    }

    let provider_blocks = extract_blocks_with_attr(xml, "emailProvider");
    let Some((provider_attrs, provider_body)) = provider_blocks.first() else {
        return Err("Could not parse <emailProvider> block.".to_string());
    };

    let provider_id = extract_attr(provider_attrs, "id");
    let display_name = extract_tag_text(provider_body, "displayName")
        .or_else(|| extract_tag_text(provider_body, "displayShortName"));
    let domains = extract_all_tag_texts(provider_body, "domain");

    let mut incoming_servers = Vec::new();
    for (attrs, body) in extract_blocks_with_attr(provider_body, "incomingServer") {
        let proto = extract_attr(&attrs, "type")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let Ok(incoming_proto) = IncomingProtocol::from_lossy(&proto) else {
            continue;
        };
        let Some(hostname) = extract_tag_text(&body, "hostname") else {
            continue;
        };
        let port = extract_tag_text(&body, "port")
            .and_then(|p| p.parse::<u16>().ok())
            .filter(|&p| p > 0)
            .unwrap_or_else(|| incoming_proto.default_port(SocketSecurity::SslTls));
        let socket_raw = extract_tag_text(&body, "socketType");
        let security = map_socket_type(socket_raw.as_deref(), incoming_proto.as_str(), port);
        let auths = extract_all_tag_texts(&body, "authentication");
        let (auth_method, supports_oauth2) = map_auth_methods(&auths);
        let username_tpl = extract_tag_text(&body, "username").unwrap_or_default();
        let username = expand_username_template(&username_tpl, email);

        incoming_servers.push(AutoconfigServerOption {
            protocol: incoming_proto.as_str().to_string(),
            hostname,
            port,
            security,
            auth_method,
            username,
            supports_oauth2,
        });
    }

    let mut outgoing_servers = Vec::new();
    for (attrs, body) in extract_blocks_with_attr(provider_body, "outgoingServer") {
        let proto = extract_attr(&attrs, "type")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if proto != "smtp" {
            continue;
        }
        let Some(hostname) = extract_tag_text(&body, "hostname") else {
            continue;
        };
        let port = extract_tag_text(&body, "port")
            .and_then(|p| p.parse::<u16>().ok())
            .filter(|&p| p > 0)
            .unwrap_or(465);
        let socket_raw = extract_tag_text(&body, "socketType");
        let security = map_socket_type(socket_raw.as_deref(), "smtp", port);
        let auths = extract_all_tag_texts(&body, "authentication");
        let (auth_method, supports_oauth2) = map_auth_methods(&auths);
        let username_tpl = extract_tag_text(&body, "username").unwrap_or_default();
        let username = expand_username_template(&username_tpl, email);

        outgoing_servers.push(AutoconfigServerOption {
            protocol: "smtp".to_string(),
            hostname,
            port,
            security,
            auth_method,
            username,
            supports_oauth2,
        });
    }

    if incoming_servers.is_empty() && outgoing_servers.is_empty() {
        return Err("Autoconfig XML contained no usable IMAP, POP3, or SMTP servers.".to_string());
    }

    Ok(AutoconfigDocument {
        provider_id,
        display_name,
        domains,
        incoming_servers,
        outgoing_servers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_thunderbird_ispdb_xml_with_imap_pop3_and_smtp() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<clientConfig version="1.1">
  <emailProvider id="example.org">
    <domain>example.org</domain>
    <displayName>Example Mail</displayName>
    <incomingServer type="imap">
      <hostname>imap.example.org</hostname>
      <port>993</port>
      <socketType>SSL</socketType>
      <authentication>password-cleartext</authentication>
      <username>%EMAILADDRESS%</username>
    </incomingServer>
    <incomingServer type="pop3">
      <hostname>pop.example.org</hostname>
      <port>995</port>
      <socketType>SSL</socketType>
      <authentication>password-cleartext</authentication>
      <username>%EMAILLOCALPART%</username>
    </incomingServer>
    <outgoingServer type="smtp">
      <hostname>smtp.example.org</hostname>
      <port>587</port>
      <socketType>STARTTLS</socketType>
      <authentication>OAuth2</authentication>
      <authentication>password-cleartext</authentication>
      <username>%EMAILADDRESS%</username>
    </outgoingServer>
  </emailProvider>
</clientConfig>"#;

        let doc = parse_config_xml(xml, "alice@example.org").unwrap();
        assert_eq!(doc.display_name.as_deref(), Some("Example Mail"));
        assert_eq!(doc.incoming_servers.len(), 2);
        assert_eq!(doc.incoming_servers[0].protocol, "imap");
        assert_eq!(doc.incoming_servers[0].hostname, "imap.example.org");
        assert_eq!(doc.incoming_servers[0].security, SocketSecurity::SslTls);
        assert_eq!(doc.incoming_servers[0].username, "alice@example.org");
        assert_eq!(doc.incoming_servers[1].protocol, "pop3");
        assert_eq!(doc.incoming_servers[1].username, "alice");
        assert_eq!(doc.outgoing_servers.len(), 1);
        assert_eq!(doc.outgoing_servers[0].port, 587);
        assert_eq!(doc.outgoing_servers[0].security, SocketSecurity::StartTls);
        assert!(doc.outgoing_servers[0].supports_oauth2);
        assert_eq!(
            doc.outgoing_servers[0].auth_method,
            AuthMethod::PasswordCleartext
        );
    }

    #[test]
    fn builds_thunderbird_autoconfig_urls_in_order() {
        let urls = candidate_autoconfig_urls("Example.COM.");
        assert_eq!(
            urls[0].0,
            "https://autoconfig.example.com/mail/config-v1.1.xml"
        );
        assert_eq!(
            urls[1].0,
            "https://example.com/.well-known/autoconfig/mail/config-v1.1.xml"
        );
        assert_eq!(
            urls[2].0,
            "https://autoconfig.thunderbird.net/v1.1/example.com"
        );
    }
}
