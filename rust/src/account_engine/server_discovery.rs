//! Provider-independent multi-stage server discovery engine.
//!
//! Discovery pipeline (matching Thunderbird's proven strategy):
//! 1. Known provider presets (domain table).
//! 2. DNS MX lookup to recognize hosted email platforms without misusing MX host as IMAP/SMTP.
//! 3. Domain Autoconfig XML & Mozilla Thunderbird ISPDB (`config-v1.1.xml`) over verified TLS 1.2+.
//! 4. RFC 6186 DNS SRV records (`_imaps._tcp`, `_imap._tcp`, `_pop3s._tcp`, `_pop3._tcp`, `_submissions._tcp`, `_submission._tcp`).
//! 5. Banner-verified protocol probing (`imap.*`, `pop.*`, `smtp.*`, `mail.*`).
//! 6. Clean fallback flagging `requires_manual = true` with collected diagnostics.

use crate::account_engine::account_config::{
    extract_domain, AuthMethod, ConfigConfidence, ConfigSource, IncomingProtocol, SocketSecurity,
};
use crate::account_engine::autoconfig::{
    candidate_autoconfig_urls, parse_config_xml, AutoconfigServerOption,
};
use crate::account_engine::tls::build_tls_connector;
use crate::providers::provider_config::ProviderRegistry;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const MAX_AUTOCONFIG_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryStep {
    pub stage: String,
    pub status: String, // "matched" | "not_found" | "error" | "skipped"
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SrvRecord {
    pub priority: u16,
    pub weight: u16,
    pub port: u16,
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredServer {
    pub protocol: String, // "imap" | "pop3" | "smtp"
    pub hostname: String,
    pub port: u16,
    pub security: SocketSecurity,
    pub auth_method: AuthMethod,
    pub username: String,
    pub supports_oauth2: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryReport {
    pub email: String,
    pub domain: String,
    pub found: bool,
    pub requires_manual: bool,
    pub provider_name: String,
    pub source: ConfigSource,
    pub confidence: ConfigConfidence,
    pub recommended_incoming: Option<DiscoveredServer>,
    pub recommended_outgoing: Option<DiscoveredServer>,
    pub incoming_options: Vec<DiscoveredServer>,
    pub outgoing_options: Vec<DiscoveredServer>,
    pub mx_hosts: Vec<String>,
    pub note: Option<String>,
    pub steps: Vec<DiscoveryStep>,
}

#[allow(async_fn_in_trait)]
pub trait DiscoveryTransport {
    async fn fetch_text(&self, url: &str) -> Result<Option<String>, String>;
    async fn lookup_mx(&self, domain: &str) -> Result<Vec<String>, String>;
    async fn lookup_srv(&self, srv_name: &str) -> Result<Vec<SrvRecord>, String>;
    async fn probe_banner(
        &self,
        host: &str,
        port: u16,
        security: SocketSecurity,
        expected_prefix: &str,
    ) -> bool;
}

pub struct SystemDiscoveryTransport;

impl DiscoveryTransport for SystemDiscoveryTransport {
    async fn fetch_text(&self, url: &str) -> Result<Option<String>, String> {
        https_get_with_redirects(url, 3).await
    }

    async fn lookup_mx(&self, domain: &str) -> Result<Vec<String>, String> {
        run_nslookup_mx(domain).await
    }

    async fn lookup_srv(&self, srv_name: &str) -> Result<Vec<SrvRecord>, String> {
        run_nslookup_srv(srv_name).await
    }

    async fn probe_banner(
        &self,
        host: &str,
        port: u16,
        security: SocketSecurity,
        expected_prefix: &str,
    ) -> bool {
        probe_mail_banner(host, port, security, expected_prefix).await
    }
}

pub struct ServerDiscovery;

impl ServerDiscovery {
    pub async fn discover(email: &str, preferred_protocol: IncomingProtocol) -> DiscoveryReport {
        Self::discover_with_transport(email, preferred_protocol, &SystemDiscoveryTransport).await
    }

    pub async fn discover_with_transport<T: DiscoveryTransport>(
        email: &str,
        preferred_protocol: IncomingProtocol,
        transport: &T,
    ) -> DiscoveryReport {
        let trimmed = email.trim().to_string();
        let Some(domain) = extract_domain(&trimmed) else {
            return DiscoveryReport {
                email: trimmed,
                domain: String::new(),
                found: false,
                requires_manual: true,
                provider_name: "Manual Configuration".to_string(),
                source: ConfigSource::Manual,
                confidence: ConfigConfidence::Low,
                recommended_incoming: None,
                recommended_outgoing: None,
                incoming_options: Vec::new(),
                outgoing_options: Vec::new(),
                mx_hosts: Vec::new(),
                note: Some(
                    "Enter a valid email address before auto-detecting settings.".to_string(),
                ),
                steps: vec![DiscoveryStep {
                    stage: "validate_email".to_string(),
                    status: "error".to_string(),
                    detail: "Invalid email domain.".to_string(),
                }],
            };
        };

        let mut steps = Vec::new();

        // 1. Known provider preset
        if let Some(preset) = ProviderRegistry::get_preset_for_email(&trimmed) {
            steps.push(DiscoveryStep {
                stage: "known_provider".to_string(),
                status: "matched".to_string(),
                detail: format!("Matched built-in configuration for {}.", preset.name),
            });
            return report_from_preset(
                &trimmed,
                &domain,
                &preset,
                preferred_protocol,
                ConfigSource::Preset,
                Vec::new(),
                steps,
            );
        }
        steps.push(DiscoveryStep {
            stage: "known_provider".to_string(),
            status: "not_found".to_string(),
            detail: format!("No built-in preset for domain '{domain}'."),
        });

        // 2. Domain Autoconfig XML & Mozilla Thunderbird ISPDB
        for (url, source_tag) in candidate_autoconfig_urls(&domain) {
            match transport.fetch_text(&url).await {
                Ok(Some(body)) => match parse_config_xml(&body, &trimmed) {
                    Ok(doc) => {
                        let source = if source_tag == "ispdb" {
                            ConfigSource::Ispdb
                        } else {
                            ConfigSource::DomainAutoconfig
                        };
                        steps.push(DiscoveryStep {
                            stage: source_tag.to_string(),
                            status: "matched".to_string(),
                            detail: format!("Loaded configuration from {url}."),
                        });
                        let incoming_options: Vec<DiscoveredServer> = doc
                            .incoming_servers
                            .into_iter()
                            .map(map_autoconfig_server)
                            .collect();
                        let outgoing_options: Vec<DiscoveredServer> = doc
                            .outgoing_servers
                            .into_iter()
                            .map(map_autoconfig_server)
                            .collect();
                        let rec_in = pick_incoming(&incoming_options, preferred_protocol);
                        let rec_out = outgoing_options.first().cloned();
                        let provider_name = doc
                            .display_name
                            .unwrap_or_else(|| format!("Mail server for {domain}"));
                        return DiscoveryReport {
                            email: trimmed,
                            domain,
                            found: rec_in.is_some() && rec_out.is_some(),
                            requires_manual: rec_in.is_none() || rec_out.is_none(),
                            provider_name,
                            source,
                            confidence: ConfigConfidence::High,
                            recommended_incoming: rec_in,
                            recommended_outgoing: rec_out,
                            incoming_options,
                            outgoing_options,
                            mx_hosts: Vec::new(),
                            note: Some(format!("Discovered via {}.", source.display_name())),
                            steps,
                        };
                    }
                    Err(e) => {
                        steps.push(DiscoveryStep {
                            stage: source_tag.to_string(),
                            status: "not_found".to_string(),
                            detail: format!("Invalid XML at {url}: {e}"),
                        });
                    }
                },
                Ok(None) => {
                    steps.push(DiscoveryStep {
                        stage: source_tag.to_string(),
                        status: "not_found".to_string(),
                        detail: format!("No autoconfig found at {url}."),
                    });
                }
                Err(e) => {
                    steps.push(DiscoveryStep {
                        stage: source_tag.to_string(),
                        status: "error".to_string(),
                        detail: format!("Could not query {url}: {e}"),
                    });
                }
            }
        }

        // 3. DNS MX lookup (identifies hosted provider platforms; never copies MX host as IMAP/SMTP)
        let mx_hosts = match transport.lookup_mx(&domain).await {
            Ok(hosts) => hosts,
            Err(e) => {
                steps.push(DiscoveryStep {
                    stage: "dns_mx".to_string(),
                    status: "error".to_string(),
                    detail: format!("DNS MX lookup failed: {e}"),
                });
                Vec::new()
            }
        };
        if !mx_hosts.is_empty() {
            for mx in &mx_hosts {
                if let Some(preset) = ProviderRegistry::detect_provider_from_mx(mx) {
                    steps.push(DiscoveryStep {
                        stage: "dns_mx".to_string(),
                        status: "matched".to_string(),
                        detail: format!("MX record '{mx}' identified {}.", preset.name),
                    });
                    return report_from_preset(
                        &trimmed,
                        &domain,
                        &preset,
                        preferred_protocol,
                        ConfigSource::DnsMxHint,
                        mx_hosts,
                        steps,
                    );
                }
            }
            steps.push(DiscoveryStep {
                stage: "dns_mx".to_string(),
                status: "not_found".to_string(),
                detail: format!(
                    "Found MX records ({}), no known hosted platform matched.",
                    mx_hosts.join(", ")
                ),
            });
        } else {
            steps.push(DiscoveryStep {
                stage: "dns_mx".to_string(),
                status: "not_found".to_string(),
                detail: "No MX records returned.".to_string(),
            });
        }

        // 4. RFC 6186 DNS SRV discovery
        let mut incoming_options = Vec::new();
        let mut outgoing_options = Vec::new();
        for (srv, proto, security) in [
            (
                format!("_imaps._tcp.{domain}"),
                "imap",
                SocketSecurity::SslTls,
            ),
            (
                format!("_imap._tcp.{domain}"),
                "imap",
                SocketSecurity::StartTls,
            ),
            (
                format!("_pop3s._tcp.{domain}"),
                "pop3",
                SocketSecurity::SslTls,
            ),
            (
                format!("_pop3._tcp.{domain}"),
                "pop3",
                SocketSecurity::StartTls,
            ),
        ] {
            if let Ok(mut records) = transport.lookup_srv(&srv).await {
                records.sort_by_key(|r| (r.priority, std::cmp::Reverse(r.weight)));
                if let Some(best) = records
                    .into_iter()
                    .find(|r| !r.target.is_empty() && r.target != "." && r.port > 0)
                {
                    incoming_options.push(DiscoveredServer {
                        protocol: proto.to_string(),
                        hostname: best.target,
                        port: best.port,
                        security,
                        auth_method: AuthMethod::PasswordCleartext,
                        username: trimmed.clone(),
                        supports_oauth2: false,
                    });
                }
            }
        }
        for (srv, security) in [
            (
                format!("_submissions._tcp.{domain}"),
                SocketSecurity::SslTls,
            ),
            (
                format!("_submission._tcp.{domain}"),
                SocketSecurity::StartTls,
            ),
        ] {
            if let Ok(mut records) = transport.lookup_srv(&srv).await {
                records.sort_by_key(|r| (r.priority, std::cmp::Reverse(r.weight)));
                if let Some(best) = records
                    .into_iter()
                    .find(|r| !r.target.is_empty() && r.target != "." && r.port > 0)
                {
                    outgoing_options.push(DiscoveredServer {
                        protocol: "smtp".to_string(),
                        hostname: best.target,
                        port: best.port,
                        security,
                        auth_method: AuthMethod::PasswordCleartext,
                        username: trimmed.clone(),
                        supports_oauth2: false,
                    });
                }
            }
        }
        if !incoming_options.is_empty() || !outgoing_options.is_empty() {
            let rec_in = pick_incoming(&incoming_options, preferred_protocol);
            let rec_out = outgoing_options.first().cloned();
            steps.push(DiscoveryStep {
                stage: "dns_srv".to_string(),
                status: "matched".to_string(),
                detail: "Discovered mail servers via RFC 6186 DNS SRV records.".to_string(),
            });
            return DiscoveryReport {
                email: trimmed,
                domain: domain.clone(),
                found: rec_in.is_some() && rec_out.is_some(),
                requires_manual: rec_in.is_none() || rec_out.is_none(),
                provider_name: domain,
                source: ConfigSource::DnsSrv,
                confidence: ConfigConfidence::High,
                recommended_incoming: rec_in,
                recommended_outgoing: rec_out,
                incoming_options,
                outgoing_options,
                mx_hosts,
                note: Some("Discovered via DNS SRV (RFC 6186).".to_string()),
                steps,
            };
        }
        steps.push(DiscoveryStep {
            stage: "dns_srv".to_string(),
            status: "not_found".to_string(),
            detail: "No RFC 6186 SRV records found.".to_string(),
        });

        // 5. Banner-verified protocol probing for custom domains / cPanel hosting
        let imap_candidates = [
            (format!("imap.{domain}"), 993u16, SocketSecurity::SslTls),
            (format!("mail.{domain}"), 993u16, SocketSecurity::SslTls),
            (format!("imap.{domain}"), 143u16, SocketSecurity::StartTls),
            (format!("mail.{domain}"), 143u16, SocketSecurity::StartTls),
        ];
        for (host, port, sec) in imap_candidates {
            if transport.probe_banner(&host, port, sec, "* OK").await {
                incoming_options.push(DiscoveredServer {
                    protocol: "imap".to_string(),
                    hostname: host,
                    port,
                    security: sec,
                    auth_method: AuthMethod::PasswordCleartext,
                    username: trimmed.clone(),
                    supports_oauth2: false,
                });
                break;
            }
        }
        let pop_candidates = [
            (format!("pop.{domain}"), 995u16, SocketSecurity::SslTls),
            (format!("pop3.{domain}"), 995u16, SocketSecurity::SslTls),
            (format!("mail.{domain}"), 995u16, SocketSecurity::SslTls),
        ];
        for (host, port, sec) in pop_candidates {
            if transport.probe_banner(&host, port, sec, "+OK").await {
                incoming_options.push(DiscoveredServer {
                    protocol: "pop3".to_string(),
                    hostname: host,
                    port,
                    security: sec,
                    auth_method: AuthMethod::PasswordCleartext,
                    username: trimmed.clone(),
                    supports_oauth2: false,
                });
                break;
            }
        }
        let smtp_candidates = [
            (format!("smtp.{domain}"), 465u16, SocketSecurity::SslTls),
            (format!("mail.{domain}"), 465u16, SocketSecurity::SslTls),
            (format!("smtp.{domain}"), 587u16, SocketSecurity::StartTls),
            (format!("mail.{domain}"), 587u16, SocketSecurity::StartTls),
        ];
        for (host, port, sec) in smtp_candidates {
            if transport.probe_banner(&host, port, sec, "220").await {
                outgoing_options.push(DiscoveredServer {
                    protocol: "smtp".to_string(),
                    hostname: host,
                    port,
                    security: sec,
                    auth_method: AuthMethod::PasswordCleartext,
                    username: trimmed.clone(),
                    supports_oauth2: false,
                });
                break;
            }
        }
        if !incoming_options.is_empty() && !outgoing_options.is_empty() {
            let rec_in = pick_incoming(&incoming_options, preferred_protocol);
            let rec_out = outgoing_options.first().cloned();
            steps.push(DiscoveryStep {
                stage: "banner_probe".to_string(),
                status: "matched".to_string(),
                detail: "Verified mail protocol banners on domain hosts.".to_string(),
            });
            return DiscoveryReport {
                email: trimmed,
                domain: domain.clone(),
                found: true,
                requires_manual: false,
                provider_name: domain,
                source: ConfigSource::Probed,
                confidence: ConfigConfidence::Medium,
                recommended_incoming: rec_in,
                recommended_outgoing: rec_out,
                incoming_options,
                outgoing_options,
                mx_hosts,
                note: Some(
                    "Detected via live protocol banner probing. Verify before connecting."
                        .to_string(),
                ),
                steps,
            };
        }
        steps.push(DiscoveryStep {
            stage: "banner_probe".to_string(),
            status: "not_found".to_string(),
            detail: "No standard mail server banners responded.".to_string(),
        });

        // 6. Clean manual fallback
        DiscoveryReport {
            email: trimmed,
            domain: domain.clone(),
            found: false,
            requires_manual: true,
            provider_name: domain,
            source: ConfigSource::Manual,
            confidence: ConfigConfidence::Low,
            recommended_incoming: None,
            recommended_outgoing: None,
            incoming_options,
            outgoing_options,
            mx_hosts,
            note: Some(
                "Could not automatically detect mail servers for this domain. Enter your IMAP/POP3 and SMTP settings manually."
                    .to_string(),
            ),
            steps,
        }
    }
}

fn map_autoconfig_server(opt: AutoconfigServerOption) -> DiscoveredServer {
    DiscoveredServer {
        protocol: opt.protocol,
        hostname: opt.hostname,
        port: opt.port,
        security: opt.security,
        auth_method: opt.auth_method,
        username: opt.username,
        supports_oauth2: opt.supports_oauth2,
    }
}

fn pick_incoming(
    options: &[DiscoveredServer],
    preferred: IncomingProtocol,
) -> Option<DiscoveredServer> {
    options
        .iter()
        .find(|o| o.protocol.eq_ignore_ascii_case(preferred.as_str()))
        .or_else(|| options.first())
        .cloned()
}

fn report_from_preset(
    email: &str,
    domain: &str,
    preset: &crate::providers::provider_config::ProviderPreset,
    preferred_protocol: IncomingProtocol,
    source: ConfigSource,
    mx_hosts: Vec<String>,
    steps: Vec<DiscoveryStep>,
) -> DiscoveryReport {
    let default_auth_method = if matches!(
        preset.name,
        "Gmail" | "Google Workspace" | "Apple iCloud" | "Yahoo Mail"
    ) {
        AuthMethod::AppPassword
    } else {
        AuthMethod::PasswordCleartext
    };
    let mut incoming_options = Vec::new();
    if !preset.imap_host.is_empty() {
        incoming_options.push(DiscoveredServer {
            protocol: "imap".to_string(),
            hostname: preset.imap_host.to_string(),
            port: preset.imap_port,
            security: if preset.imap_ssl {
                SocketSecurity::SslTls
            } else {
                SocketSecurity::StartTls
            },
            auth_method: default_auth_method,
            username: email.to_string(),
            supports_oauth2: false,
        });
    }
    if !preset.pop3_host.is_empty() {
        incoming_options.push(DiscoveredServer {
            protocol: "pop3".to_string(),
            hostname: preset.pop3_host.to_string(),
            port: preset.pop3_port,
            security: if preset.pop3_ssl {
                SocketSecurity::SslTls
            } else {
                SocketSecurity::StartTls
            },
            auth_method: default_auth_method,
            username: email.to_string(),
            supports_oauth2: false,
        });
    }
    let outgoing_options = vec![DiscoveredServer {
        protocol: "smtp".to_string(),
        hostname: preset.smtp_host.to_string(),
        port: preset.smtp_port,
        security: if preset.smtp_ssl {
            SocketSecurity::SslTls
        } else {
            SocketSecurity::StartTls
        },
        auth_method: default_auth_method,
        username: email.to_string(),
        supports_oauth2: false,
    }];
    let rec_in = pick_incoming(&incoming_options, preferred_protocol);
    let rec_out = outgoing_options.first().cloned();
    DiscoveryReport {
        email: email.to_string(),
        domain: domain.to_string(),
        found: true,
        requires_manual: false,
        provider_name: preset.name.to_string(),
        source,
        confidence: ConfigConfidence::High,
        recommended_incoming: rec_in,
        recommended_outgoing: rec_out,
        incoming_options,
        outgoing_options,
        mx_hosts,
        note: preset.notes.map(|s| s.to_string()),
        steps,
    }
}

/// Parses `nslookup -type=MX <domain>` output into sorted target hostnames.
pub fn parse_nslookup_mx_output(output: &str) -> Vec<String> {
    let mut pairs: Vec<(u16, String)> = Vec::new();
    for line in output.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(pos) = lower.find("mail exchanger") {
            let after = line[pos..].split('=').nth(1).unwrap_or("").trim();
            let host = after.trim_end_matches('.').to_ascii_lowercase();
            let pref = lower
                .find("mx preference")
                .and_then(|i| {
                    line[i..]
                        .split('=')
                        .nth(1)
                        .and_then(|s| s.split(',').next())
                        .and_then(|n| n.trim().parse::<u16>().ok())
                })
                .unwrap_or(100);
            if !host.is_empty() && !host.contains(' ') {
                pairs.push((pref, host));
            }
        }
    }
    pairs.sort_by_key(|(p, _)| *p);
    let mut out = Vec::new();
    for (_, h) in pairs {
        if !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

/// Parses `nslookup -type=SRV <srv_name>` output into structured `SrvRecord` items.
pub fn parse_nslookup_srv_output(output: &str) -> Vec<SrvRecord> {
    let mut records = Vec::new();
    let mut priority: Option<u16> = None;
    let mut weight: Option<u16> = None;
    let mut port: Option<u16> = None;

    for line in output.lines() {
        let lower = line.to_ascii_lowercase();
        let trimmed = lower.trim();
        if let Some(val) = trimmed.strip_prefix("priority") {
            priority = val.split('=').nth(1).and_then(|s| s.trim().parse().ok());
        } else if let Some(val) = trimmed.strip_prefix("weight") {
            weight = val.split('=').nth(1).and_then(|s| s.trim().parse().ok());
        } else if let Some(val) = trimmed.strip_prefix("port") {
            port = val.split('=').nth(1).and_then(|s| s.trim().parse().ok());
        } else if let Some(val) = trimmed.strip_prefix("svr hostname") {
            let target = val
                .split('=')
                .nth(1)
                .map(|s| s.trim().trim_end_matches('.').to_string())
                .unwrap_or_default();
            if let Some(p) = port {
                records.push(SrvRecord {
                    priority: priority.unwrap_or(0),
                    weight: weight.unwrap_or(0),
                    port: p,
                    target,
                });
            }
            priority = None;
            weight = None;
            port = None;
        }
    }
    records
}

async fn run_nslookup_mx(domain: &str) -> Result<Vec<String>, String> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(6),
        tokio::process::Command::new("nslookup")
            .arg("-type=MX")
            .arg(domain)
            .output(),
    )
    .await
    .map_err(|_| "DNS MX lookup timed out".to_string())?
    .map_err(|e| format!("Failed to invoke system DNS resolver: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(parse_nslookup_mx_output(&stdout))
}

async fn run_nslookup_srv(srv_name: &str) -> Result<Vec<SrvRecord>, String> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(6),
        tokio::process::Command::new("nslookup")
            .arg("-type=SRV")
            .arg(srv_name)
            .output(),
    )
    .await
    .map_err(|_| "DNS SRV lookup timed out".to_string())?
    .map_err(|e| format!("Failed to invoke system DNS resolver: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(parse_nslookup_srv_output(&stdout))
}

async fn probe_mail_banner(
    host: &str,
    port: u16,
    security: SocketSecurity,
    expected_prefix: &str,
) -> bool {
    let addr = format!("{host}:{port}");
    let Ok(Ok(tcp)) =
        tokio::time::timeout(std::time::Duration::from_secs(4), TcpStream::connect(&addr)).await
    else {
        return false;
    };

    if matches!(security, SocketSecurity::SslTls) {
        let Ok(connector) = build_tls_connector() else {
            return false;
        };
        let Ok(Ok(tls)) = tokio::time::timeout(
            std::time::Duration::from_secs(4),
            connector.connect(host, tcp),
        )
        .await
        else {
            return false;
        };
        let mut reader = BufReader::new(tls);
        let mut line = String::new();
        matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), reader.read_line(&mut line)).await,
            Ok(Ok(n)) if n > 0 && line.trim_start().to_ascii_uppercase().starts_with(&expected_prefix.to_ascii_uppercase())
        )
    } else {
        let mut reader = BufReader::new(tcp);
        let mut line = String::new();
        matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), reader.read_line(&mut line)).await,
            Ok(Ok(n)) if n > 0 && line.trim_start().to_ascii_uppercase().starts_with(&expected_prefix.to_ascii_uppercase())
        )
    }
}

async fn https_get_with_redirects(
    initial_url: &str,
    max_redirects: u8,
) -> Result<Option<String>, String> {
    let mut url = url::Url::parse(initial_url.trim())
        .map_err(|e| format!("Invalid autoconfig URL '{initial_url}': {e}"))?;
    for _ in 0..=max_redirects {
        if !url.username().is_empty() || url.password().is_some() {
            return Err("Autoconfig URL must not contain credentials.".to_string());
        }
        let use_tls = match url.scheme() {
            "https" => true,
            "http" => false,
            other => return Err(format!("Unsupported autoconfig URL scheme '{other}'.")),
        };
        let host = url
            .host_str()
            .ok_or_else(|| "Autoconfig URL is missing host.".to_string())?
            .to_string();
        let port = url
            .port_or_known_default()
            .ok_or_else(|| "Invalid port in autoconfig URL.".to_string())?;
        let authority = match url.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.clone(),
        };
        let path_and_query = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_string(),
        };

        let request = format!(
            "GET {path_and_query} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: CelestialMail/1.0\r\nAccept: application/xml, text/xml, */*;q=0.5\r\nConnection: close\r\n\r\n"
        );
        let addr = format!("{host}:{port}");
        let tcp =
            tokio::time::timeout(std::time::Duration::from_secs(6), TcpStream::connect(&addr))
                .await
                .map_err(|_| format!("Timed out connecting to {host}"))?
                .map_err(|e| format!("Failed connecting to {host}: {e}"))?;

        let mut buf = Vec::new();
        if use_tls {
            let tls = build_tls_connector()?;
            let mut stream =
                tokio::time::timeout(std::time::Duration::from_secs(6), tls.connect(&host, tcp))
                    .await
                    .map_err(|_| format!("TLS handshake timed out with {host}"))?
                    .map_err(|e| format!("TLS error with {host}: {e}"))?;
            stream
                .write_all(request.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            stream.flush().await.map_err(|e| e.to_string())?;
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(8),
                stream
                    .take(MAX_AUTOCONFIG_BYTES as u64)
                    .read_to_end(&mut buf),
            )
            .await
            .map_err(|_| format!("Timed out reading response from {host}"))?;
        } else {
            let mut stream = tcp;
            stream
                .write_all(request.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            stream.flush().await.map_err(|e| e.to_string())?;
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(8),
                stream
                    .take(MAX_AUTOCONFIG_BYTES as u64)
                    .read_to_end(&mut buf),
            )
            .await
            .map_err(|_| format!("Timed out reading response from {host}"))?;
        }

        let resp_str = String::from_utf8_lossy(&buf);
        let Some((headers, body)) = resp_str.split_once("\r\n\r\n") else {
            return Ok(None);
        };
        let status = headers
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if let Some(loc) = headers
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("location:"))
                .map(|l| l[9..].trim())
            {
                let next_url = url
                    .join(loc)
                    .map_err(|e| format!("Invalid autoconfig redirect URL '{loc}': {e}"))?;
                if use_tls && next_url.scheme() == "http" {
                    return Err(
                        "Refusing insecure HTTPS-to-HTTP redirect during autoconfig discovery."
                            .to_string(),
                    );
                }
                url = next_url;
                continue;
            }
        }
        if !(200..300).contains(&status) {
            return Ok(None);
        }
        return Ok(Some(body.to_string()));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockTransport {
        xml_responses: std::collections::HashMap<String, String>,
        mx: Vec<String>,
        srv: std::collections::HashMap<String, Vec<SrvRecord>>,
        banners: std::collections::HashSet<(String, u16)>,
    }

    impl DiscoveryTransport for MockTransport {
        async fn fetch_text(&self, url: &str) -> Result<Option<String>, String> {
            Ok(self.xml_responses.get(url).cloned())
        }
        async fn lookup_mx(&self, _domain: &str) -> Result<Vec<String>, String> {
            Ok(self.mx.clone())
        }
        async fn lookup_srv(&self, srv_name: &str) -> Result<Vec<SrvRecord>, String> {
            Ok(self.srv.get(srv_name).cloned().unwrap_or_default())
        }
        async fn probe_banner(
            &self,
            host: &str,
            port: u16,
            _security: SocketSecurity,
            _expected_prefix: &str,
        ) -> bool {
            self.banners.contains(&(host.to_string(), port))
        }
    }

    #[tokio::test]
    async fn discovers_custom_domain_via_ispdb_xml() {
        let mut xml_map = std::collections::HashMap::new();
        xml_map.insert(
            "https://autoconfig.thunderbird.net/v1.1/mycorp.example".to_string(),
            r#"<clientConfig version="1.1"><emailProvider id="mycorp">
                <displayName>MyCorp Mail</displayName>
                <incomingServer type="imap"><hostname>imap.mycorp.example</hostname><port>993</port><socketType>SSL</socketType><authentication>password-cleartext</authentication><username>%EMAILADDRESS%</username></incomingServer>
                <incomingServer type="pop3"><hostname>pop.mycorp.example</hostname><port>995</port><socketType>SSL</socketType><authentication>password-cleartext</authentication><username>%EMAILADDRESS%</username></incomingServer>
                <outgoingServer type="smtp"><hostname>smtp.mycorp.example</hostname><port>465</port><socketType>SSL</socketType><authentication>password-cleartext</authentication><username>%EMAILADDRESS%</username></outgoingServer>
            </emailProvider></clientConfig>"#
                .to_string(),
        );
        let t = MockTransport {
            xml_responses: xml_map,
            mx: vec![],
            srv: Default::default(),
            banners: Default::default(),
        };
        let rep = ServerDiscovery::discover_with_transport(
            "ops@mycorp.example",
            IncomingProtocol::Pop3,
            &t,
        )
        .await;
        assert!(rep.found);
        assert_eq!(rep.source, ConfigSource::Ispdb);
        assert_eq!(rep.provider_name, "MyCorp Mail");
        assert_eq!(
            rep.recommended_incoming.unwrap().hostname,
            "pop.mycorp.example"
        );
        assert_eq!(
            rep.recommended_outgoing.unwrap().hostname,
            "smtp.mycorp.example"
        );
    }

    #[tokio::test]
    async fn falls_back_to_srv_then_manual_when_unknown() {
        let mut srv_map = std::collections::HashMap::new();
        srv_map.insert(
            "_imaps._tcp.srvmail.example".to_string(),
            vec![SrvRecord {
                priority: 0,
                weight: 1,
                port: 993,
                target: "mail.srvmail.example".to_string(),
            }],
        );
        srv_map.insert(
            "_submissions._tcp.srvmail.example".to_string(),
            vec![SrvRecord {
                priority: 0,
                weight: 1,
                port: 465,
                target: "smtp.srvmail.example".to_string(),
            }],
        );
        let t_srv = MockTransport {
            xml_responses: Default::default(),
            mx: vec![],
            srv: srv_map,
            banners: Default::default(),
        };
        let rep = ServerDiscovery::discover_with_transport(
            "u@srvmail.example",
            IncomingProtocol::Imap,
            &t_srv,
        )
        .await;
        assert!(rep.found);
        assert_eq!(rep.source, ConfigSource::DnsSrv);

        let t_empty = MockTransport {
            xml_responses: Default::default(),
            mx: vec![],
            srv: Default::default(),
            banners: Default::default(),
        };
        let manual = ServerDiscovery::discover_with_transport(
            "u@unknown-xyz.example",
            IncomingProtocol::Imap,
            &t_empty,
        )
        .await;
        assert!(!manual.found);
        assert!(manual.requires_manual);
        assert_eq!(manual.source, ConfigSource::Manual);
    }

    #[test]
    fn parses_windows_nslookup_mx_and_srv_outputs() {
        let mx_out = "example.com\tMX preference = 10, mail exchanger = mail2.example.com\nexample.com\tMX preference = 1, mail exchanger = mail1.example.com.\n";
        assert_eq!(
            parse_nslookup_mx_output(mx_out),
            vec!["mail1.example.com", "mail2.example.com"]
        );

        let srv_out = "priority       = 5\nweight         = 10\nport           = 993\nsvr hostname   = imap.example.com\n";
        let srvs = parse_nslookup_srv_output(srv_out);
        assert_eq!(srvs.len(), 1);
        assert_eq!(srvs[0].target, "imap.example.com");
        assert_eq!(srvs[0].port, 993);
    }
}
