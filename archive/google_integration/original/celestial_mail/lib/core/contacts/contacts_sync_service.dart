import 'dart:convert';
import 'dart:io';

import 'package:http/http.dart' as http;

import '../models/contact.dart';
import '../models/email_account.dart';
import '../rust/native_mail_service.dart';

class ContactsSyncReport {
  final int pulled;
  final int deleted;
  final int photosSynced;
  final List<String> errors;

  const ContactsSyncReport({
    this.pulled = 0,
    this.deleted = 0,
    this.photosSynced = 0,
    this.errors = const [],
  });
}

/// Provider contact and profile-photo synchronization for:
/// - Google People API (syncToken + profile photos)
/// - Microsoft Graph Contacts API (delta query + /photo/$value)
/// - iCloud CardDAV (PROPFIND discovery + REPORT addressbook-query + vCard PHOTO)
class ContactsSyncService {
  static final ContactsSyncService instance = ContactsSyncService();

  final http.Client _client;
  final NativeMailService _native;
  final String? _storageRootOverride;

  ContactsSyncService({
    http.Client? client,
    NativeMailService? native,
    String? storageRootOverride,
  }) : _client = client ?? http.Client(),
       _native = native ?? NativeMailService.instance,
       _storageRootOverride = storageRootOverride;

  static bool supportsAccount(EmailAccount acc) {
    if (!acc.isActive || !acc.hasCredentials) return false;
    if (acc.providerType == ProviderType.gmail &&
        acc.authMode == AuthMode.oauth2) {
      return true;
    }
    if ((acc.providerType == ProviderType.outlook ||
            acc.providerType == ProviderType.microsoft365) &&
        acc.authMode == AuthMode.oauth2) {
      return true;
    }
    if (acc.providerType == ProviderType.icloud) {
      return true;
    }
    return false;
  }

  Future<ContactsSyncReport> syncAccount(EmailAccount acc) async {
    if (!supportsAccount(acc)) {
      return const ContactsSyncReport();
    }
    final settings = await _native.getSettings();
    final token = await _native.getAccountAccessCredential(acc.id);

    if (acc.providerType == ProviderType.gmail &&
        acc.authMode == AuthMode.oauth2) {
      return _syncGooglePeople(acc, token, settings);
    }
    if ((acc.providerType == ProviderType.outlook ||
            acc.providerType == ProviderType.microsoft365) &&
        acc.authMode == AuthMode.oauth2) {
      return _syncMicrosoftGraph(acc, token, settings);
    }
    if (acc.providerType == ProviderType.icloud) {
      return _syncICloudCardDav(acc, token, settings);
    }
    return const ContactsSyncReport();
  }

  Future<ContactRecord?> pushLocalUpsert(
    EmailAccount acc,
    ContactRecord contact,
  ) async {
    if (!supportsAccount(acc)) return null;
    final token = await _native.getAccountAccessCredential(acc.id);

    if (acc.providerType == ProviderType.gmail &&
        acc.authMode == AuthMode.oauth2) {
      return _pushGoogleContact(acc, token, contact);
    }
    if ((acc.providerType == ProviderType.outlook ||
            acc.providerType == ProviderType.microsoft365) &&
        acc.authMode == AuthMode.oauth2) {
      return _pushMicrosoftContact(acc, token, contact);
    }
    if (acc.providerType == ProviderType.icloud) {
      final settings = await _native.getSettings();
      return _pushICloudContact(acc, token, settings, contact);
    }
    return null;
  }

  Future<void> pushLocalDelete(EmailAccount acc, ContactRecord contact) async {
    final remoteId = contact.remoteId;
    if (remoteId == null || remoteId.isEmpty || !supportsAccount(acc)) return;
    final token = await _native.getAccountAccessCredential(acc.id);

    if (acc.providerType == ProviderType.gmail &&
        acc.authMode == AuthMode.oauth2) {
      final res = await _client.delete(
        Uri.parse(
          'https://people.googleapis.com/v1/$remoteId:deleteContact',
        ),
        headers: {'Authorization': 'Bearer $token'},
      );
      if (res.statusCode >= 400 && res.statusCode != 404) {
        throw Exception(
          'Google contact delete failed (${res.statusCode}): ${res.body}',
        );
      }
    } else if ((acc.providerType == ProviderType.outlook ||
            acc.providerType == ProviderType.microsoft365) &&
        acc.authMode == AuthMode.oauth2) {
      final res = await _client.delete(
        Uri.parse('https://graph.microsoft.com/v1.0/me/contacts/$remoteId'),
        headers: {'Authorization': 'Bearer $token'},
      );
      if (res.statusCode >= 400 && res.statusCode != 404) {
        throw Exception(
          'Microsoft contact delete failed (${res.statusCode}): ${res.body}',
        );
      }
    } else if (acc.providerType == ProviderType.icloud) {
      final settings = await _native.getSettings();
      final bookUrl = settings['contacts_icloud_url.${acc.id}'];
      if (bookUrl != null && bookUrl.isNotEmpty) {
        final target = bookUrl.endsWith('/')
            ? '$bookUrl$remoteId.vcf'
            : '$bookUrl/$remoteId.vcf';
        final basicAuth =
            'Basic ${base64Encode(utf8.encode('${acc.emailAddress}:$token'))}';
        final res = await _client.delete(
          Uri.parse(target),
          headers: {'Authorization': basicAuth},
        );
        if (res.statusCode >= 400 && res.statusCode != 404) {
          throw Exception(
            'iCloud contact delete failed (${res.statusCode}): ${res.body}',
          );
        }
      }
    }
  }

  Future<ContactsSyncReport> _syncGooglePeople(
    EmailAccount acc,
    String token,
    Map<String, String> settings,
  ) async {
    final syncTokenKey = 'contacts_sync_token.${acc.id}';
    String? syncToken = settings[syncTokenKey];
    int pulled = 0;
    int deleted = 0;
    int photosSynced = 0;
    final errors = <String>[];

    const personFields =
        'names,emailAddresses,phoneNumbers,organizations,biographies,photos';
    String? pageToken;
    String? nextSyncToken;
    var retriedFull = false;

    while (true) {
      final params = <String, String>{
        'personFields': personFields,
        'pageSize': '500',
        'requestSyncToken': 'true',
      };
      if (syncToken != null && syncToken.isNotEmpty) {
        params['syncToken'] = syncToken;
      }
      if (pageToken != null && pageToken.isNotEmpty) {
        params['pageToken'] = pageToken;
      }

      final uri = Uri.https(
        'people.googleapis.com',
        '/v1/people/me/connections',
        params,
      );
      final res = await _client.get(
        uri,
        headers: {'Authorization': 'Bearer $token'},
      );

      if (res.statusCode == 410 && !retriedFull) {
        retriedFull = true;
        syncToken = null;
        pageToken = null;
        continue;
      }

      if (res.statusCode < 200 || res.statusCode >= 300) {
        errors.add(
          'Google Contacts sync failed (${res.statusCode}): ${res.body}',
        );
        return ContactsSyncReport(
          pulled: pulled,
          deleted: deleted,
          photosSynced: photosSynced,
          errors: errors,
        );
      }

      final data = jsonDecode(res.body) as Map<String, dynamic>;
      final connections = data['connections'] as List<dynamic>? ?? const [];
      for (final raw in connections) {
        final person = raw as Map<String, dynamic>;
        final resourceName = person['resourceName'] as String?;
        if (resourceName == null || resourceName.isEmpty) continue;

        final localId = _localContactId('gpeople', acc.id, resourceName);
        final metadata = person['metadata'] as Map<String, dynamic>? ?? const {};
        if (metadata['deleted'] == true) {
          await _native.deleteContact(localId);
          deleted++;
          continue;
        }

        final name = _firstNonEmpty(
          (person['names'] as List<dynamic>?)
                  ?.map((n) => (n as Map<String, dynamic>)['displayName']?.toString())
                  .toList() ??
              const [],
        );
        final email = _firstNonEmpty(
          (person['emailAddresses'] as List<dynamic>?)
                  ?.map((e) => (e as Map<String, dynamic>)['value']?.toString())
                  .toList() ??
              const [],
        );
        final phone = _firstNonEmpty(
          (person['phoneNumbers'] as List<dynamic>?)
                  ?.map((p) => (p as Map<String, dynamic>)['value']?.toString())
                  .toList() ??
              const [],
        );
        final company = _firstNonEmpty(
          (person['organizations'] as List<dynamic>?)
                  ?.map((o) => (o as Map<String, dynamic>)['name']?.toString())
                  .toList() ??
              const [],
        );
        final notes = _firstNonEmpty(
          (person['biographies'] as List<dynamic>?)
                  ?.map((b) => (b as Map<String, dynamic>)['value']?.toString())
                  .toList() ??
              const [],
        );

        final displayName = name ?? email ?? resourceName;
        String? photoPath;
        final photos = person['photos'] as List<dynamic>? ?? const [];
        final nonDefaultPhoto = photos
            .cast<Map<String, dynamic>>()
            .where((p) => p['default'] != true && (p['url']?.toString().isNotEmpty ?? false))
            .firstOrNull;
        final photoUrl = nonDefaultPhoto?['url']?.toString();
        if (photoUrl != null && photoUrl.isNotEmpty) {
          photoPath = await _downloadAndCachePhoto(
            localId,
            photoUrl,
            headers: {'Authorization': 'Bearer $token'},
          );
          if (photoPath != null) photosSynced++;
        }

        final now = DateTime.now().millisecondsSinceEpoch;
        await _native.saveContact(
          ContactRecord(
            id: localId,
            accountId: acc.id,
            remoteId: resourceName,
            etag: person['etag']?.toString(),
            displayName: displayName,
            email: email ?? '',
            phone: phone,
            company: company,
            notes: notes,
            photoPath: photoPath,
            createdAt: now,
            updatedAt: now,
          ),
        );
        pulled++;
      }

      nextSyncToken = data['nextSyncToken'] as String?;
      pageToken = data['nextPageToken'] as String?;
      if (pageToken == null || pageToken.isEmpty) break;
    }

    if (nextSyncToken != null && nextSyncToken.isNotEmpty) {
      await _native.setSetting(syncTokenKey, nextSyncToken);
    }

    return ContactsSyncReport(
      pulled: pulled,
      deleted: deleted,
      photosSynced: photosSynced,
      errors: errors,
    );
  }

  Future<ContactsSyncReport> _syncMicrosoftGraph(
    EmailAccount acc,
    String token,
    Map<String, String> settings,
  ) async {
    final deltaKey = 'contacts_delta_link.${acc.id}';
    String? nextUrl = settings[deltaKey];
    nextUrl = (nextUrl != null && nextUrl.isNotEmpty)
        ? nextUrl
        : 'https://graph.microsoft.com/v1.0/me/contacts/delta';

    int pulled = 0;
    int deleted = 0;
    int photosSynced = 0;
    final errors = <String>[];
    String? nextDeltaLink;

    while (nextUrl != null && nextUrl.isNotEmpty) {
      final res = await _client.get(
        Uri.parse(nextUrl),
        headers: {'Authorization': 'Bearer $token'},
      );
      if (res.statusCode < 200 || res.statusCode >= 300) {
        errors.add(
          'Microsoft Contacts sync failed (${res.statusCode}): ${res.body}',
        );
        return ContactsSyncReport(
          pulled: pulled,
          deleted: deleted,
          photosSynced: photosSynced,
          errors: errors,
        );
      }

      final data = jsonDecode(res.body) as Map<String, dynamic>;
      final items = data['value'] as List<dynamic>? ?? const [];
      for (final raw in items) {
        final item = raw as Map<String, dynamic>;
        final remoteId = item['id'] as String?;
        if (remoteId == null || remoteId.isEmpty) continue;

        final localId = _localContactId('msgraph', acc.id, remoteId);
        if (item.containsKey('@removed')) {
          await _native.deleteContact(localId);
          deleted++;
          continue;
        }

        final email = _firstNonEmpty(
          (item['emailAddresses'] as List<dynamic>?)
                  ?.map((e) => (e as Map<String, dynamic>)['address']?.toString())
                  .toList() ??
              const [],
        );
        final phone = _firstNonEmpty([
          item['mobilePhone']?.toString(),
          ...((item['businessPhones'] as List<dynamic>?)
                  ?.map((p) => p.toString())
                  .toList() ??
              const []),
          ...((item['homePhones'] as List<dynamic>?)
                  ?.map((p) => p.toString())
                  .toList() ??
              const []),
        ]);
        final displayName =
            _firstNonEmpty([item['displayName']?.toString(), email]) ?? remoteId;
        final company = _firstNonEmpty([item['companyName']?.toString()]);
        final notes = _firstNonEmpty([item['personalNotes']?.toString()]);

        final photoPath = await _downloadAndCachePhoto(
          localId,
          'https://graph.microsoft.com/v1.0/me/contacts/$remoteId/photo/\$value',
          headers: {'Authorization': 'Bearer $token'},
        );
        if (photoPath != null) photosSynced++;

        final now = DateTime.now().millisecondsSinceEpoch;
        await _native.saveContact(
          ContactRecord(
            id: localId,
            accountId: acc.id,
            remoteId: remoteId,
            etag: item['@odata.etag']?.toString(),
            displayName: displayName,
            email: email ?? '',
            phone: phone,
            company: company,
            notes: notes,
            photoPath: photoPath,
            createdAt: now,
            updatedAt: now,
          ),
        );
        pulled++;
      }

      nextDeltaLink = data['@odata.deltaLink'] as String?;
      nextUrl = data['@odata.nextLink'] as String?;
    }

    if (nextDeltaLink != null && nextDeltaLink.isNotEmpty) {
      await _native.setSetting(deltaKey, nextDeltaLink);
    }

    return ContactsSyncReport(
      pulled: pulled,
      deleted: deleted,
      photosSynced: photosSynced,
      errors: errors,
    );
  }

  Future<ContactsSyncReport> _syncICloudCardDav(
    EmailAccount acc,
    String appPassword,
    Map<String, String> settings,
  ) async {
    final basicAuth =
        'Basic ${base64Encode(utf8.encode('${acc.emailAddress}:$appPassword'))}';
    final errors = <String>[];
    int pulled = 0;
    int photosSynced = 0;

    final addressBookUrl = await _discoverICloudAddressBook(
      acc,
      basicAuth,
      settings,
    );
    if (addressBookUrl == null || addressBookUrl.isEmpty) {
      errors.add(
        'Could not discover iCloud CardDAV address book. Verify your Apple app-specific password.',
      );
      return ContactsSyncReport(errors: errors);
    }

    final reportReq = http.Request('REPORT', Uri.parse(addressBookUrl))
      ..headers.addAll({
        'Authorization': basicAuth,
        'Depth': '1',
        'Content-Type': 'application/xml',
      })
      ..body = '''<?xml version="1.0" encoding="utf-8" ?>
<c:addressbook-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:carddav">
  <d:prop><d:getetag/><c:address-data/></d:prop>
</c:addressbook-query>''';
    final reportRes = await http.Response.fromStream(
      await _client.send(reportReq),
    );
    if (reportRes.statusCode < 200 || reportRes.statusCode >= 300) {
      errors.add('iCloud CardDAV REPORT failed (${reportRes.statusCode})');
      return ContactsSyncReport(errors: errors);
    }

    final blocks = RegExp(
      r'<[^>]*address-data[^>]*>([\s\S]*?)</[^>]*address-data>',
      caseSensitive: false,
    ).allMatches(reportRes.body);

    for (final match in blocks) {
      final vcard = _unescapeXml(match.group(1) ?? '');
      final parsed = await _parseVCard(acc.id, vcard);
      if (parsed == null) continue;
      if (parsed.photoPath != null) photosSynced++;
      await _native.saveContact(parsed);
      pulled++;
    }

    return ContactsSyncReport(
      pulled: pulled,
      photosSynced: photosSynced,
      errors: errors,
    );
  }

  Future<String?> _discoverICloudAddressBook(
    EmailAccount acc,
    String basicAuth,
    Map<String, String> settings,
  ) async {
    final settingKey = 'contacts_icloud_url.${acc.id}';
    final cached = settings[settingKey];
    if (cached != null && cached.isNotEmpty) return cached;

    final propReq = http.Request(
      'PROPFIND',
      Uri.parse('https://contacts.icloud.com/'),
    )
      ..headers.addAll({
        'Authorization': basicAuth,
        'Depth': '0',
        'Content-Type': 'application/xml',
      })
      ..body = '''<?xml version="1.0" encoding="utf-8" ?>
<d:propfind xmlns:d="DAV:"><d:prop><d:current-user-principal/></d:prop></d:propfind>''';
    final propRes = await http.Response.fromStream(await _client.send(propReq));
    if (propRes.statusCode < 200 || propRes.statusCode >= 300) return null;

    final hrefMatch = RegExp(
      r'<[^>]*href[^>]*>([^<]+)</[^>]*href>',
      caseSensitive: false,
    ).firstMatch(propRes.body);
    if (hrefMatch == null) return null;

    final principalPath = hrefMatch.group(1)!;
    final principalUri = principalPath.startsWith('http')
        ? Uri.parse(principalPath)
        : Uri.parse('https://contacts.icloud.com$principalPath');

    final homeReq = http.Request('PROPFIND', principalUri)
      ..headers.addAll({
        'Authorization': basicAuth,
        'Depth': '0',
        'Content-Type': 'application/xml',
      })
      ..body = '''<?xml version="1.0" encoding="utf-8" ?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:carddav">
  <d:prop><c:addressbook-home-set/></d:prop>
</d:propfind>''';
    final homeRes = await http.Response.fromStream(await _client.send(homeReq));
    final homeMatch = RegExp(
      r'<[^>]*addressbook-home-set[^>]*>[\s\S]*?<[^>]*href[^>]*>([^<]+)</[^>]*href>',
      caseSensitive: false,
    ).firstMatch(homeRes.body);
    if (homeMatch == null) return null;

    final homeHref = homeMatch.group(1)!;
    final homeUrl = homeHref.startsWith('http')
        ? homeHref
        : 'https://contacts.icloud.com$homeHref';

    // Discover the first addressbook collection inside addressbook-home-set
    final listReq = http.Request('PROPFIND', Uri.parse(homeUrl))
      ..headers.addAll({
        'Authorization': basicAuth,
        'Depth': '1',
        'Content-Type': 'application/xml',
      })
      ..body = '''<?xml version="1.0" encoding="utf-8" ?>
<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/></d:prop></d:propfind>''';
    final listRes = await http.Response.fromStream(await _client.send(listReq));
    final responseBlocks = RegExp(
      r'<[^>]*response[^>]*>([\s\S]*?)</[^>]*response>',
      caseSensitive: false,
    ).allMatches(listRes.body);

    String resolvedUrl = homeUrl;
    for (final block in responseBlocks) {
      final xml = block.group(1) ?? '';
      if (!RegExp(r'<[^>]*addressbook\b', caseSensitive: false).hasMatch(xml)) {
        continue;
      }
      final colHref = RegExp(
        r'<[^>]*href[^>]*>([^<]+)</[^>]*href>',
        caseSensitive: false,
      ).firstMatch(xml)?.group(1);
      if (colHref != null && colHref.isNotEmpty) {
        resolvedUrl = colHref.startsWith('http')
            ? colHref
            : 'https://contacts.icloud.com$colHref';
        break;
      }
    }

    await _native.setSetting(settingKey, resolvedUrl);
    return resolvedUrl;
  }

  Future<ContactRecord?> _pushGoogleContact(
    EmailAccount acc,
    String token,
    ContactRecord contact,
  ) async {
    final payload = <String, dynamic>{
      if (contact.etag != null && contact.etag!.isNotEmpty) 'etag': contact.etag,
      'names': [
        {'givenName': contact.displayName},
      ],
      if (contact.email.trim().isNotEmpty)
        'emailAddresses': [
          {'value': contact.email.trim()},
        ],
      if (contact.phone != null && contact.phone!.trim().isNotEmpty)
        'phoneNumbers': [
          {'value': contact.phone!.trim()},
        ],
      if (contact.company != null && contact.company!.trim().isNotEmpty)
        'organizations': [
          {'name': contact.company!.trim()},
        ],
      if (contact.notes != null && contact.notes!.trim().isNotEmpty)
        'biographies': [
          {'value': contact.notes!.trim()},
        ],
    };

    final headers = {
      'Authorization': 'Bearer $token',
      'Content-Type': 'application/json',
    };
    final remoteId = contact.remoteId;
    final res = (remoteId == null || remoteId.isEmpty)
        ? await _client.post(
            Uri.parse('https://people.googleapis.com/v1/people:createContact'),
            headers: headers,
            body: jsonEncode(payload),
          )
        : await _client.patch(
            Uri.parse(
              'https://people.googleapis.com/v1/$remoteId:updateContact?updatePersonFields=names,emailAddresses,phoneNumbers,organizations,biographies',
            ),
            headers: headers,
            body: jsonEncode(payload),
          );

    if (res.statusCode < 200 || res.statusCode >= 300) {
      throw Exception(
        'Google contact push failed (${res.statusCode}): ${res.body}',
      );
    }

    final decoded = jsonDecode(res.body) as Map<String, dynamic>;
    final newRemoteId = decoded['resourceName']?.toString() ?? remoteId;
    final now = DateTime.now().millisecondsSinceEpoch;
    final updated = contact.copyWith(
      accountId: () => acc.id,
      remoteId: () => newRemoteId,
      etag: () => decoded['etag']?.toString(),
      updatedAt: now,
    );
    await _native.saveContact(updated);
    return updated;
  }

  Future<ContactRecord?> _pushMicrosoftContact(
    EmailAccount acc,
    String token,
    ContactRecord contact,
  ) async {
    final payload = {
      'givenName': contact.displayName,
      'displayName': contact.displayName,
      if (contact.email.trim().isNotEmpty)
        'emailAddresses': [
          {'address': contact.email.trim(), 'name': contact.displayName},
        ],
      if (contact.phone != null && contact.phone!.trim().isNotEmpty)
        'mobilePhone': contact.phone!.trim(),
      if (contact.company != null && contact.company!.trim().isNotEmpty)
        'companyName': contact.company!.trim(),
      if (contact.notes != null && contact.notes!.trim().isNotEmpty)
        'personalNotes': contact.notes!.trim(),
    };
    final headers = {
      'Authorization': 'Bearer $token',
      'Content-Type': 'application/json',
    };
    final remoteId = contact.remoteId;
    final res = (remoteId == null || remoteId.isEmpty)
        ? await _client.post(
            Uri.parse('https://graph.microsoft.com/v1.0/me/contacts'),
            headers: headers,
            body: jsonEncode(payload),
          )
        : await _client.patch(
            Uri.parse('https://graph.microsoft.com/v1.0/me/contacts/$remoteId'),
            headers: headers,
            body: jsonEncode(payload),
          );

    if (res.statusCode < 200 || res.statusCode >= 300) {
      throw Exception(
        'Microsoft contact push failed (${res.statusCode}): ${res.body}',
      );
    }
    final decoded = jsonDecode(res.body) as Map<String, dynamic>;
    final now = DateTime.now().millisecondsSinceEpoch;
    final updated = contact.copyWith(
      accountId: () => acc.id,
      remoteId: () => decoded['id']?.toString() ?? remoteId,
      etag: () => decoded['@odata.etag']?.toString(),
      updatedAt: now,
    );
    await _native.saveContact(updated);
    return updated;
  }

  Future<ContactRecord?> _pushICloudContact(
    EmailAccount acc,
    String appPassword,
    Map<String, String> settings,
    ContactRecord contact,
  ) async {
    final basicAuth =
        'Basic ${base64Encode(utf8.encode('${acc.emailAddress}:$appPassword'))}';
    final bookUrl = await _discoverICloudAddressBook(acc, basicAuth, settings);
    if (bookUrl == null || bookUrl.isEmpty) {
      throw Exception('iCloud address book URL unavailable.');
    }

    final uid = (contact.remoteId != null && contact.remoteId!.isNotEmpty)
        ? contact.remoteId!
        : contact.id;
    final target = bookUrl.endsWith('/') ? '$bookUrl$uid.vcf' : '$bookUrl/$uid.vcf';
    final vcard = _buildVCard(uid, contact);

    final req = http.Request('PUT', Uri.parse(target))
      ..headers.addAll({
        'Authorization': basicAuth,
        'Content-Type': 'text/vcard; charset=utf-8',
        if (contact.etag != null && contact.etag!.isNotEmpty)
          'If-Match': contact.etag!,
      })
      ..body = vcard;
    final res = await http.Response.fromStream(await _client.send(req));
    if (res.statusCode < 200 || res.statusCode >= 300) {
      throw Exception('iCloud contact push failed (${res.statusCode})');
    }

    final now = DateTime.now().millisecondsSinceEpoch;
    final updated = contact.copyWith(
      accountId: () => acc.id,
      remoteId: () => uid,
      etag: () => res.headers['etag'] ?? contact.etag,
      updatedAt: now,
    );
    await _native.saveContact(updated);
    return updated;
  }

  Future<ContactRecord?> _parseVCard(String accountId, String raw) async {
    final unfolded = raw
        .replaceAll('\r\n ', '')
        .replaceAll('\r\n\t', '')
        .replaceAll('\n ', '')
        .replaceAll('\n\t', '');
    final lines = unfolded.split(RegExp(r'\r?\n'));

    String? uid;
    String? fn;
    String? n;
    String? email;
    String? phone;
    String? org;
    String? note;
    String? photoData;
    String photoExt = 'jpg';

    for (final line in lines) {
      final colonIdx = line.indexOf(':');
      if (colonIdx <= 0) continue;
      final left = line.substring(0, colonIdx).toUpperCase();
      final value = line.substring(colonIdx + 1).trim();
      final key = left.split(';').first;

      switch (key) {
        case 'UID':
          uid = value;
        case 'FN':
          fn = _unescapeVCard(value);
        case 'N':
          n = _unescapeVCard(
            value
                .split(';')
                .where((p) => p.trim().isNotEmpty)
                .toList()
                .reversed
                .join(' '),
          );
        case 'EMAIL':
          email ??= value;
        case 'TEL':
          phone ??= value;
        case 'ORG':
          org ??= _unescapeVCard(value.split(';').first);
        case 'NOTE':
          note ??= _unescapeVCard(value);
        case 'PHOTO':
          if (photoData == null && value.isNotEmpty) {
            if (left.contains('PNG')) {
              photoExt = 'png';
            }
            if (value.startsWith('data:image/')) {
              final comma = value.indexOf(',');
              if (comma > 0) {
                if (value.substring(0, comma).toLowerCase().contains('png')) {
                  photoExt = 'png';
                }
                photoData = value.substring(comma + 1);
              }
            } else if (left.contains('BASE64') ||
                left.contains('ENCODING=B') ||
                !value.startsWith('http')) {
              photoData = value;
            }
          }
      }
    }

    if ((uid == null || uid.isEmpty) &&
        (fn == null || fn.isEmpty) &&
        (email == null || email.isEmpty)) {
      return null;
    }

    final remoteId = (uid != null && uid.isNotEmpty)
        ? uid
        : (email ?? fn ?? DateTime.now().microsecondsSinceEpoch.toString());
    final localId = _localContactId('icloud', accountId, remoteId);
    final displayName = _firstNonEmpty([fn, n, email]) ?? remoteId;

    String? photoPath;
    if (photoData != null && photoData.isNotEmpty) {
      try {
        final bytes = base64Decode(photoData.replaceAll(RegExp(r'\s+'), ''));
        if (bytes.isNotEmpty) {
          photoPath = await _writePhotoBytes(localId, bytes, ext: photoExt);
        }
      } catch (_) {}
    }

    final now = DateTime.now().millisecondsSinceEpoch;
    return ContactRecord(
      id: localId,
      accountId: accountId,
      remoteId: remoteId,
      displayName: displayName,
      email: email ?? '',
      phone: phone,
      company: org,
      notes: note,
      photoPath: photoPath,
      createdAt: now,
      updatedAt: now,
    );
  }

  Future<String?> _downloadAndCachePhoto(
    String localContactId,
    String url, {
    Map<String, String> headers = const {},
  }) async {
    try {
      final res = await _client.get(Uri.parse(url), headers: headers);
      if (res.statusCode < 200 ||
          res.statusCode >= 300 ||
          res.bodyBytes.isEmpty) {
        return null;
      }
      final contentType = (res.headers['content-type'] ?? '').toLowerCase();
      final ext = contentType.contains('png') ? 'png' : 'jpg';
      return await _writePhotoBytes(localContactId, res.bodyBytes, ext: ext);
    } catch (_) {
      return null;
    }
  }

  Future<String?> _writePhotoBytes(
    String localContactId,
    List<int> bytes, {
    String ext = 'jpg',
  }) async {
    final root = _storageRootOverride ?? _native.storageRoot;
    if (root == null || root.isEmpty) return null;

    final photosDir = Directory(
      '$root${Platform.pathSeparator}Contacts${Platform.pathSeparator}Photos',
    );
    await photosDir.create(recursive: true);
    final safeName = localContactId.replaceAll(RegExp(r'[^a-zA-Z0-9._-]'), '_');
    final file = File('${photosDir.path}${Platform.pathSeparator}$safeName.$ext');
    await file.writeAsBytes(bytes, flush: true);
    return file.path;
  }

  static String _localContactId(
    String prefix,
    String accountId,
    String remoteId,
  ) {
    final safeRemote = remoteId.replaceAll(RegExp(r'[^a-zA-Z0-9._-]'), '_');
    return '${prefix}_${accountId}_$safeRemote';
  }

  static String? _firstNonEmpty(List<String?> values) {
    for (final v in values) {
      if (v != null && v.trim().isNotEmpty) return v.trim();
    }
    return null;
  }

  static String _unescapeXml(String s) => s
      .replaceAll('&lt;', '<')
      .replaceAll('&gt;', '>')
      .replaceAll('&amp;', '&')
      .replaceAll('&quot;', '"')
      .replaceAll('&apos;', "'");

  static String _unescapeVCard(String s) => s
      .replaceAll(r'\n', '\n')
      .replaceAll(r'\N', '\n')
      .replaceAll(r'\,', ',')
      .replaceAll(r'\;', ';')
      .replaceAll(r'\\', '\\');

  static String _buildVCard(String uid, ContactRecord c) {
    final buf = StringBuffer()
      ..writeln('BEGIN:VCARD')
      ..writeln('VERSION:3.0')
      ..writeln('UID:$uid')
      ..writeln('FN:${c.displayName}')
      ..writeln('N:;${c.displayName};;;');
    if (c.email.trim().isNotEmpty) buf.writeln('EMAIL:${c.email.trim()}');
    if (c.phone != null && c.phone!.trim().isNotEmpty) {
      buf.writeln('TEL:${c.phone!.trim()}');
    }
    if (c.company != null && c.company!.trim().isNotEmpty) {
      buf.writeln('ORG:${c.company!.trim()}');
    }
    if (c.notes != null && c.notes!.trim().isNotEmpty) {
      buf.writeln('NOTE:${c.notes!.trim().replaceAll('\n', r'\n')}');
    }
    buf.writeln('END:VCARD');
    return buf.toString();
  }
}
