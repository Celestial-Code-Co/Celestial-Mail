import 'dart:async';
import 'dart:convert';
import 'dart:io';

class DiscoveredMailSettings {
  final String incomingProtocol; // 'imap' or 'pop3'
  final String incomingHost;
  final int incomingPort;
  final bool incomingSsl;
  final String smtpHost;
  final int smtpPort;
  final bool smtpSsl;
  final String source;

  const DiscoveredMailSettings({
    required this.incomingProtocol,
    required this.incomingHost,
    required this.incomingPort,
    required this.incomingSsl,
    required this.smtpHost,
    required this.smtpPort,
    required this.smtpSsl,
    required this.source,
  });
}

/// Auto-discovers IMAP/POP3 and SMTP settings for an email domain using:
/// 1. Built-in well-known provider presets
/// 2. Domain autoconfig & Mozilla ISPDB (config-v1.1.xml)
/// 3. Direct TCP/TLS port probing on standard mail subdomains
class ServerAutodiscovery {
  static const Map<String, DiscoveredMailSettings> _knownDomains = {
    'gmail.com': DiscoveredMailSettings(
      incomingProtocol: 'imap',
      incomingHost: 'imap.gmail.com',
      incomingPort: 993,
      incomingSsl: true,
      smtpHost: 'smtp.gmail.com',
      smtpPort: 465,
      smtpSsl: true,
      source: 'Built-in Gmail preset',
    ),
    'googlemail.com': DiscoveredMailSettings(
      incomingProtocol: 'imap',
      incomingHost: 'imap.gmail.com',
      incomingPort: 993,
      incomingSsl: true,
      smtpHost: 'smtp.gmail.com',
      smtpPort: 465,
      smtpSsl: true,
      source: 'Built-in Gmail preset',
    ),
    'fastmail.com': DiscoveredMailSettings(
      incomingProtocol: 'imap',
      incomingHost: 'imap.fastmail.com',
      incomingPort: 993,
      incomingSsl: true,
      smtpHost: 'smtp.fastmail.com',
      smtpPort: 465,
      smtpSsl: true,
      source: 'Built-in Fastmail preset',
    ),
    'fastmail.fm': DiscoveredMailSettings(
      incomingProtocol: 'imap',
      incomingHost: 'imap.fastmail.com',
      incomingPort: 993,
      incomingSsl: true,
      smtpHost: 'smtp.fastmail.com',
      smtpPort: 465,
      smtpSsl: true,
      source: 'Built-in Fastmail preset',
    ),
    'zoho.com': DiscoveredMailSettings(
      incomingProtocol: 'imap',
      incomingHost: 'imap.zoho.com',
      incomingPort: 993,
      incomingSsl: true,
      smtpHost: 'smtp.zoho.com',
      smtpPort: 465,
      smtpSsl: true,
      source: 'Built-in Zoho preset',
    ),
    'aol.com': DiscoveredMailSettings(
      incomingProtocol: 'imap',
      incomingHost: 'imap.aol.com',
      incomingPort: 993,
      incomingSsl: true,
      smtpHost: 'smtp.aol.com',
      smtpPort: 465,
      smtpSsl: true,
      source: 'Built-in AOL preset',
    ),
    'gmx.com': DiscoveredMailSettings(
      incomingProtocol: 'imap',
      incomingHost: 'imap.gmx.com',
      incomingPort: 993,
      incomingSsl: true,
      smtpHost: 'mail.gmx.com',
      smtpPort: 587,
      smtpSsl: false,
      source: 'Built-in GMX preset',
    ),
    'gmx.de': DiscoveredMailSettings(
      incomingProtocol: 'imap',
      incomingHost: 'imap.gmx.net',
      incomingPort: 993,
      incomingSsl: true,
      smtpHost: 'mail.gmx.net',
      smtpPort: 587,
      smtpSsl: false,
      source: 'Built-in GMX preset',
    ),
    'web.de': DiscoveredMailSettings(
      incomingProtocol: 'imap',
      incomingHost: 'imap.web.de',
      incomingPort: 993,
      incomingSsl: true,
      smtpHost: 'smtp.web.de',
      smtpPort: 587,
      smtpSsl: false,
      source: 'Built-in WEB.DE preset',
    ),
    'yandex.com': DiscoveredMailSettings(
      incomingProtocol: 'imap',
      incomingHost: 'imap.yandex.com',
      incomingPort: 993,
      incomingSsl: true,
      smtpHost: 'smtp.yandex.com',
      smtpPort: 465,
      smtpSsl: true,
      source: 'Built-in Yandex preset',
    ),
    'mail.com': DiscoveredMailSettings(
      incomingProtocol: 'imap',
      incomingHost: 'imap.mail.com',
      incomingPort: 993,
      incomingSsl: true,
      smtpHost: 'smtp.mail.com',
      smtpPort: 587,
      smtpSsl: false,
      source: 'Built-in Mail.com preset',
    ),
  };

  static Future<DiscoveredMailSettings?> discover(
    String email, {
    String preferredProtocol = 'imap',
  }) async {
    final trimmed = email.trim().toLowerCase();
    final atIdx = trimmed.indexOf('@');
    if (atIdx < 1 || atIdx == trimmed.length - 1) return null;
    final domain = trimmed.substring(atIdx + 1);
    if ((domain == 'gmail.com' || domain == 'googlemail.com') &&
        preferredProtocol == 'pop3') {
      return const DiscoveredMailSettings(
        incomingProtocol: 'pop3',
        incomingHost: 'pop.gmail.com',
        incomingPort: 995,
        incomingSsl: true,
        smtpHost: 'smtp.gmail.com',
        smtpPort: 465,
        smtpSsl: true,
        source: 'Built-in Gmail preset',
      );
    }

    if (preferredProtocol == 'imap' && _knownDomains.containsKey(domain)) {
      return _knownDomains[domain];
    }

    // 2. Try domain autoconfig and Mozilla ISPDB
    final autoconfigUrls = [
      Uri.parse(
        'https://autoconfig.$domain/mail/config-v1.1.xml?emailaddress=${Uri.encodeQueryComponent(trimmed)}',
      ),
      Uri.parse('https://$domain/.well-known/autoconfig/mail/config-v1.1.xml'),
      Uri.parse('https://autoconfig.thunderbird.net/v1.1/$domain'),
    ];

    for (final url in autoconfigUrls) {
      final xml = await _fetchText(url);
      if (xml != null) {
        final parsed = _parseAutoconfigXml(xml, preferredProtocol, url.host);
        if (parsed != null) return parsed;
      }
    }

    // 3. Fallback: probe common hostnames & ports directly
    return _probeCommonHosts(domain, preferredProtocol);
  }

  static Future<String?> _fetchText(Uri uri) async {
    final client = HttpClient()..connectionTimeout = const Duration(seconds: 4);
    try {
      final req = await client.getUrl(uri).timeout(const Duration(seconds: 4));
      final res = await req.close().timeout(const Duration(seconds: 4));
      if (res.statusCode < 200 || res.statusCode >= 300) return null;
      return await res
          .transform(utf8.decoder)
          .join()
          .timeout(const Duration(seconds: 4));
    } catch (_) {
      return null;
    } finally {
      client.close(force: true);
    }
  }

  static DiscoveredMailSettings? _parseAutoconfigXml(
    String xml,
    String preferredProtocol,
    String sourceHost,
  ) {
    final incomingBlocks = RegExp(
      r'<incomingServer\s+type="([^"]+)"[^>]*>([\s\S]*?)</incomingServer>',
      caseSensitive: false,
    ).allMatches(xml);

    String? inHost;
    int? inPort;
    bool? inSsl;
    String? matchedProto;

    for (final m in incomingBlocks) {
      final type = (m.group(1) ?? '').toLowerCase();
      if (type != preferredProtocol && matchedProto != null) continue;
      if (type != 'imap' && type != 'pop3') continue;
      final block = m.group(2) ?? '';
      final host = _extractTag(block, 'hostname');
      final port = int.tryParse(_extractTag(block, 'port') ?? '');
      final socketType = (_extractTag(block, 'socketType') ?? '').toUpperCase();
      if (host != null && port != null) {
        inHost = host;
        inPort = port;
        inSsl = socketType == 'SSL';
        matchedProto = type;
        if (type == preferredProtocol) break;
      }
    }

    final outgoingBlocks = RegExp(
      r'<outgoingServer\s+type="smtp"[^>]*>([\s\S]*?)</outgoingServer>',
      caseSensitive: false,
    ).allMatches(xml);

    String? outHost;
    int? outPort;
    bool? outSsl;

    for (final m in outgoingBlocks) {
      final block = m.group(1) ?? '';
      final host = _extractTag(block, 'hostname');
      final port = int.tryParse(_extractTag(block, 'port') ?? '');
      final socketType = (_extractTag(block, 'socketType') ?? '').toUpperCase();
      if (host != null && port != null) {
        outHost = host;
        outPort = port;
        outSsl = socketType == 'SSL';
        break;
      }
    }

    if (inHost == null || inPort == null || matchedProto == null) return null;

    return DiscoveredMailSettings(
      incomingProtocol: matchedProto,
      incomingHost: inHost,
      incomingPort: inPort,
      incomingSsl: inSsl ?? true,
      smtpHost:
          outHost ?? inHost.replaceFirst(RegExp(r'^(imap|pop3?)\.'), 'smtp.'),
      smtpPort: outPort ?? 465,
      smtpSsl: outSsl ?? true,
      source: 'Autoconfig ($sourceHost)',
    );
  }

  static String? _extractTag(String block, String tag) {
    final m = RegExp(
      '<$tag>([^<]+)</$tag>',
      caseSensitive: false,
    ).firstMatch(block);
    return m?.group(1)?.trim();
  }

  static Future<DiscoveredMailSettings?> _probeCommonHosts(
    String domain,
    String preferredProtocol,
  ) async {
    final isPop = preferredProtocol == 'pop3';
    final inCandidates = isPop
        ? [
            ('pop.$domain', 995, true),
            ('pop3.$domain', 995, true),
            ('mail.$domain', 995, true),
            ('pop.$domain', 110, false),
          ]
        : [
            ('imap.$domain', 993, true),
            ('mail.$domain', 993, true),
            ('imap.$domain', 143, false),
            ('mail.$domain', 143, false),
          ];

    final outCandidates = [
      ('smtp.$domain', 465, true),
      ('smtp.$domain', 587, false),
      ('mail.$domain', 465, true),
      ('mail.$domain', 587, false),
    ];

    (String, int, bool)? foundIn;
    for (final c in inCandidates) {
      if (await _canConnect(c.$1, c.$2, c.$3)) {
        foundIn = c;
        break;
      }
    }
    if (foundIn == null) return null;

    (String, int, bool)? foundOut;
    for (final c in outCandidates) {
      if (await _canConnect(c.$1, c.$2, c.$3)) {
        foundOut = c;
        break;
      }
    }

    return DiscoveredMailSettings(
      incomingProtocol: isPop ? 'pop3' : 'imap',
      incomingHost: foundIn.$1,
      incomingPort: foundIn.$2,
      incomingSsl: foundIn.$3,
      smtpHost: foundOut?.$1 ?? 'smtp.$domain',
      smtpPort: foundOut?.$2 ?? 587,
      smtpSsl: foundOut?.$3 ?? false,
      source: 'Port probe ($domain)',
    );
  }

  static Future<bool> _canConnect(String host, int port, bool useTls) async {
    try {
      if (useTls) {
        final s = await SecureSocket.connect(
          host,
          port,
          timeout: const Duration(milliseconds: 2200),
        );
        await s.close();
      } else {
        final s = await Socket.connect(
          host,
          port,
          timeout: const Duration(milliseconds: 2200),
        );
        await s.close();
      }
      return true;
    } catch (_) {
      return false;
    }
  }
}
